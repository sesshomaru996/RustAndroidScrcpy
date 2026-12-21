use crate::bridge::{adb, dir};
use regex::Regex;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};

const WINDOW: usize = 4000;

fn read(serial: &str, command: &[&str]) -> Result<String, String> {
    adb(serial, command).map(|data| String::from_utf8_lossy(&data).into_owned())
}

fn package(args: &Value) -> Result<Option<&str>, String> {
    match args.get("package") {
        None => Ok(None),
        Some(Value::String(name))
            if name.len() <= 255
                && name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._".contains(&c)) =>
        {
            Ok(Some(name))
        }
        _ => Err("Invalid package name".into()),
    }
}

fn processes(serial: &str, name: &str) -> Result<Vec<Value>, String> {
    let ps = read(serial, &["shell", "ps", "-A", "-o", "PID,%CPU,RSS,NAME"])?;
    Ok(ps
        .lines()
        .filter_map(|row| {
            let mut parts = row.split_whitespace();
            let pid: u32 = parts.next()?.parse().ok()?;
            let cpu = parts.next()?.parse::<f64>().ok();
            let rss = parts.next()?.parse::<u64>().ok();
            let process = parts.next()?;
            if process != name && !process.strip_prefix(name)?.starts_with(':') {
                return None;
            }
            Some(json!({"pid":pid,"name":process,"cpu_pct":cpu,"rss_kb":rss}))
        })
        .collect())
}

fn metric(dump: &str, prefix: &str) -> Option<u64> {
    dump.lines().find_map(|line| {
        line.trim_start()
            .strip_prefix(prefix)?
            .split_whitespace()
            .next()?
            .trim_end_matches("ms")
            .parse()
            .ok()
    })
}

fn performance(serial: &str, name: &str, processes: &[Value]) -> Value {
    let mut result = json!({"package":name,"processes":processes});
    let mut unavailable = Vec::new();
    for (service, fields) in [
        ("meminfo", &[("TOTAL PSS:", "pss_kb")][..]),
        (
            "gfxinfo",
            &[
                ("Total frames rendered:", "frames"),
                ("Janky frames:", "janky_frames"),
                ("95th percentile:", "p95_ms"),
            ][..],
        ),
        (
            "battery",
            &[
                ("level:", "battery_level"),
                ("temperature:", "temperature_deci_c"),
            ][..],
        ),
    ] {
        let mut cmd = vec!["shell", "dumpsys", service];
        if service != "battery" {
            cmd.push(name);
        }
        let dump = read(serial, &cmd).unwrap_or_default();
        for &(key, field) in fields {
            if let Some(v) = metric(&dump, key) {
                result[field] = json!(v);
            } else {
                unavailable.push(field);
            }
        }
    }
    if !unavailable.is_empty() {
        result["unavailable"] = json!(unavailable);
    }
    result
}

fn redact(text: &str) -> String {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)(?:[\w.-]*(?:auth(?:orization)?|pwd|password|passcode|token|api[_-]?key|secret|cookie|otp|pin)\b["']?\s*[:=]|\bbearer\s+|\bbasic\s+|\beyJ[\w-]+\.).*"#
    ).unwrap()
    });
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w.+-]+@[\w.-]+").unwrap());
    EMAIL
        .replace_all(&SECRET.replace(text, "[redacted]"), "[email]")
        .into_owned()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// Translate the host action time to the device clock, which can drift even on Wi-Fi.
fn cutoff(serial: &str, args: &Value) -> Result<u64, String> {
    let Some(value) = args.get("since") else {
        return Ok(0);
    };
    let since = value
        .as_u64()
        .ok_or("since must be seconds or epoch milliseconds")?;
    let start = now_ms();
    let clock = read(serial, &["shell", "date", "+%s%3N"])?;
    let device = clock
        .trim()
        .parse::<u64>()
        .map_err(|_| "Device clock unavailable")?;
    let elapsed = if since >= 1_000_000_000_000 {
        (start + now_ms().saturating_sub(start) / 2).saturating_sub(since)
    } else {
        since * 1000
    };
    Ok(device.saturating_sub(elapsed))
}

fn severity(letter: u8) -> usize {
    b"VDIWEF".iter().position(|&v| v == letter).unwrap_or(0)
}

fn collect(
    raw: &str,
    name: Option<&str>,
    mut pids: HashSet<u64>,
    since: u64,
    args: &Value,
) -> Result<(Value, Vec<String>), String> {
    let min = match args.get("level").map(Value::as_str) {
        None | Some(Some("warn")) => 3,
        Some(Some("error")) => 4,
        Some(Some("info")) => 2,
        Some(Some("debug")) => 1,
        Some(Some("verbose")) => 0,
        _ => return Err("Expected level: error, warn, info, debug or verbose".into()),
    };
    let limit = args
        .get("limit")
        .map_or(Some(10), Value::as_u64)
        .filter(|v| (1..=100).contains(v))
        .ok_or("limit must be 1..100")? as usize;
    static ROW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(\d+)\.(\d{3})\s+(\d+)\s+\d+\s+([VDIWEF])\s+(.*)$").unwrap()
    });
    let filter = name.map(|pkg| {
        Regex::new(&format!(r"(?:^|[^\w.]){}(?:$|[^\w.])", regex::escape(pkg))).unwrap()
    });
    let mut rows = Vec::new();
    for line in raw.lines() {
        let Some(row) = ROW.captures(line) else {
            continue;
        };
        let ts = row[1]
            .parse::<u64>()
            .unwrap_or_default()
            .saturating_mul(1000)
            .saturating_add(row[2].parse::<u64>().unwrap_or_default());
        let pid = row[3].parse::<u64>().unwrap_or_default();
        let body = row.get(5).unwrap().as_str();
        let related = filter.as_ref().is_none_or(|re| re.is_match(body));
        // Process: follows FATAL EXCEPTION even if the crashed PID has left ps.
        if related && ts >= since && body.starts_with("AndroidRuntime") && body.contains("Process:")
        {
            pids.insert(pid);
        }
        if related && ts >= since && body.starts_with("DEBUG") && body.contains(">>>") {
            if let Some(pid) = body
                .split_once("pid: ")
                .and_then(|(_, text)| text.split(',').next()?.parse().ok())
            {
                pids.insert(pid);
            }
        }
        rows.push((ts, pid, row[4].as_bytes()[0], body, related));
    }
    if rows.is_empty()
        && raw
            .lines()
            .any(|line| !line.trim().is_empty() && !line.starts_with("---------"))
    {
        return Err("No parseable logcat records (expected threadtime,epoch)".into());
    }
    let truncated_window = rows.is_empty() || (rows.len() >= WINDOW && rows[0].0 > since);
    let mut groups = HashMap::new();
    let mut lines = Vec::new();
    let (mut crashes, mut errors) = (0, 0);
    for (ts, pid, level, body, related) in rows {
        if ts < since || (!related && !pids.contains(&pid)) {
            continue;
        }
        let crash = ["FATAL EXCEPTION:", "Fatal signal ", "ANR in "]
            .iter()
            .any(|s| body.contains(s));
        let rank = if crash { 6 } else { severity(level) };
        if rank < min {
            continue;
        }
        crashes += usize::from(crash);
        errors += usize::from(rank >= 4);
        let message = format!("{} {}", level as char, redact(body));
        lines.push(format!("{ts} {pid} {message}"));
        let root_cause = body.contains("Caused by:")
            || body.contains("Exception:")
            || name.is_some_and(|pkg| {
                body.split_once("at ")
                    .is_some_and(|(_, frame)| frame.starts_with(pkg))
            });
        let entry = groups.entry(message).or_insert(((rank, root_cause), 0, ts));
        entry.1 += 1;
        entry.2 = ts;
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, key)| std::cmp::Reverse(*key));
    let items: Vec<_> = groups
        .iter()
        .take(limit)
        .map(|(msg, (_, n, _))| {
            let mut brief: String = msg.chars().take(240).collect();
            if brief.len() < msg.len() {
                brief.push('…');
            }
            json!({"count": n,"message": brief})
        })
        .collect();
    Ok((
        json!({"raw_bytes":raw.len(), "truncated_window":truncated_window, "matched":lines.len(),
        "unique":groups.len(),"errors":errors,"crashes":crashes,"items":items}),
        lines,
    ))
}

pub fn contains(serial: &str, args: &Value, needle: &str) -> Result<bool, String> {
    Ok(query(serial, "logs", args, Some(needle))? == true)
}
pub fn call(serial: &str, tool: &str, args: &Value) -> Result<Value, String> {
    query(serial, tool, args, None)
}
fn query(serial: &str, tool: &str, args: &Value, needle: Option<&str>) -> Result<Value, String> {
    let name = package(args)?;
    let procs = name
        .map(|pkg| processes(serial, pkg))
        .transpose()?
        .unwrap_or_default();
    if tool == "performance" {
        return Ok(performance(
            serial,
            name.ok_or("performance requires package")?,
            &procs,
        ));
    }
    let since = cutoff(serial, args)?;
    let raw = read(
        serial,
        &[
            "logcat",
            "-d",
            "-t",
            &WINDOW.to_string(),
            "-v",
            "threadtime,epoch",
        ],
    )?;
    let pids = procs.iter().filter_map(|p| p["pid"].as_u64()).collect();
    let (mut result, lines) = collect(&raw, name, pids, since, args)?;
    if let Some(needle) = needle {
        return Ok(json!(lines.iter().any(|l| l.contains(needle))));
    }
    if tool == "debug" {
        for (key, prop) in [
            ("model", "ro.product.model"),
            ("android", "ro.build.version.release"),
        ] {
            result[key] = json!(read(serial, &["shell", "getprop", prop])?.trim());
        }
        if let Some(pkg) = name {
            let info = read(serial, &["shell", "dumpsys", "package", pkg])?;
            if let Some(version) = info
                .lines()
                .find_map(|line| line.trim().strip_prefix("versionName="))
            {
                result["version"] = json!(version);
            }
            result["performance"] = performance(serial, pkg, &procs);
        }
    }
    if !lines.is_empty() || tool == "debug" {
        let path = dir(serial).join(format!("L{}.json", now_ms()));
        let bundle = json!({"summary":result,"package":name,"lines":lines});
        fs::write(&path, bundle.to_string()).map_err(|e| e.to_string())?;
        result["artifact"] = json!(path);
        if args["detail"] == "full" {
            result["lines"] = json!(lines
                .iter()
                .rev()
                .take(args["limit"].as_u64().unwrap_or(10) as usize)
                .rev()
                .collect::<Vec<_>>());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_from_exited_process_keeps_stack_and_filters_nearby_packages() {
        let log = "10.001 21 33 E App: old\n\
                   10.003 21 33 E AndroidRuntime: FATAL EXCEPTION: main\n\
                   10.004 21 33 E AndroidRuntime: Process: app.test, PID: 21\n\
                   10.005 21 33 E App: failed apiKey=abc\n\
                   10.006 21 33 E App: failed apiKey=xyz\n\
                   10.007 42 33 E ActivityManager: ANR in app.test.other\n\
                   10.008 42 33 E ActivityManager: ANR in app.test:worker";
        let (result, lines) =
            collect(log, Some("app.test"), HashSet::new(), 10002, &json!({})).unwrap();
        assert_eq!(result["crashes"], 2);
        assert_eq!(result["matched"], 5);
        assert_eq!(result["unique"], 4);
        assert!(!lines.join("").contains("abc"));
        assert!(!lines.join("").contains("xyz"));
    }

    #[test]
    fn rejects_shell_metacharacters_and_unknown_formats() {
        assert!(package(&json!({"package":"a;id"})).is_err());
        assert!(package(&json!({"package":"-a"})).is_err());
        assert!(collect("permission denied", None, HashSet::new(), 0, &json!({})).is_err());
        assert_eq!(redact(r#""password": "abc""#), r#""[redacted]"#);
        assert_eq!(
            metric("  TOTAL PSS:   456 TOTAL RSS: 999", "TOTAL PSS:"),
            Some(456)
        );
    }
}
