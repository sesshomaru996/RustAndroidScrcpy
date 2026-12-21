use crate::bridge;
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const MAX_STEPS: usize = 128;

fn flow_path(folder: &Path, name: &Value) -> Result<PathBuf, String> {
    let name = name.as_str().unwrap_or_default();
    if !(1..=64).contains(&name.len())
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err("Workflow name: use 1–64 letters A-Z, digits, _ or -".into());
    }
    Ok(folder.join(format!("flow-{name}.json")))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::File::create_new(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn recording_step(tool: &str, args: &Value, index: usize) -> Option<Value> {
    let fields: &[&str] = match tool {
        "app" if matches!(args["action"].as_str(), Some("launch" | "stop")) => {
            &["action", "package"]
        }
        "action" => &[
            "type",
            "target",
            "ref",
            "x",
            "y",
            "ime",
            "template",
            "direction",
            "key",
            "duration_ms",
            "max_scrolls",
        ],
        "wait" => &[
            "target",
            "ref",
            "condition",
            "timeout_ms",
            "since",
            "package",
            "level",
        ],
        _ => return None,
    };
    let mut step = json!({"tool":tool});
    for &field in fields.iter().chain(["backend"].iter()) {
        if let Some(value) = args.get(field) {
            step[field] = value.clone();
        }
    }
    if tool == "action" {
        match args["type"].as_str() {
            Some("fill") if args["secret"].is_string() => step["secret"] = args["secret"].clone(),
            Some("fill") => step["text"] = json!(format!("${{INPUT_{index}}}")),
            Some("assert_text") => step["text"] = args["text"].clone(),
            _ => {}
        }
    }
    Some(step)
}

pub fn record(serial: &str, tool: &str, args: &Value) -> Result<(), String> {
    let path = bridge::dir(serial).join("recording.jsonl");
    let content = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let n = content.lines().count() + 1;
    if let Some(step) = recording_step(tool, args, n) {
        if n > MAX_STEPS {
            return Err("Recording full; stop or cancel it".into());
        }
        let mut file = OpenOptions::new()
            .append(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        writeln!(file, "{step}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn variable(value: &Value) -> Option<&str> {
    value.as_str()?.strip_prefix("${")?.strip_suffix('}')
}

// Resolve all parameters before the first device action. Never interpolate JSON source.
fn prepare(steps: &mut [Value], vars: &Value, saving: bool) -> Result<(), String> {
    if !(1..=MAX_STEPS).contains(&steps.len()) {
        return Err(format!("Expected 1..={MAX_STEPS} steps"));
    }
    for (i, step) in steps.iter_mut().enumerate() {
        if !matches!(
            step["tool"].as_str(),
            Some(
                "app"
                    | "action"
                    | "wait"
                    | "snapshot"
                    | "screenshot"
                    | "logs"
                    | "debug"
                    | "performance"
                    | "assert_no_crash"
            )
        ) {
            return Err(format!("Invalid workflow tool at step {}", i + 1));
        }
        let literal_text = step.get("text").is_some() && variable(&step["text"]).is_none();
        for value in step.as_object_mut().unwrap().values_mut() {
            if let Some(key) = variable(value) {
                *value = vars
                    .get(key)
                    .filter(|v| v.is_string() || v.is_number() || v.is_boolean())
                    .ok_or_else(|| format!("Missing scalar variable {key}"))?
                    .clone();
            }
        }
        if saving && step["type"] == "fill" && literal_text {
            return Err(
                "Use ${INPUT} or a secret reference instead of saving literal fill text".into(),
            );
        }
    }
    Ok(())
}

fn screen_for_crashes(logs: &Value) -> Result<(), String> {
    match logs["crashes"].as_u64() {
        Some(0) if logs["truncated_window"] == false => Ok(()),
        Some(n) if n > 0 => Err(format!("{n} crash/ANR records")),
        _ => Err("Cannot verify: incomplete log window".into()),
    }
}

pub fn call(serial: &str, args: &Value) -> Result<Value, String> {
    let dir = bridge::dir(serial);
    let flows = dir
        .parent()
        .ok_or("Missing automation directory")?
        .join("workflows");
    fs::create_dir_all(&flows).map_err(|e| e.to_string())?;
    if args["list"] == true {
        let mut names = Vec::new();
        for file in fs::read_dir(&flows).map_err(|e| e.to_string())? {
            let file = file.map_err(|e| e.to_string())?.file_name();
            if let Some(name) = file
                .to_string_lossy()
                .strip_prefix("flow-")
                .and_then(|s| s.strip_suffix(".json"))
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        return Ok(json!({"workflows":names}));
    }
    if let Some(record) = args.get("record") {
        let path = dir.join("recording.jsonl");
        match record.as_str() {
            Some("start") => write_new(&path, b"")?,
            Some("cancel") => fs::remove_file(path).map_err(|e| e.to_string())?,
            Some("stop") => {
                let target = flow_path(&flows, &args["name"])?;
                let steps: Vec<Value> = fs::read_to_string(&path)
                    .map_err(|e| e.to_string())?
                    .lines()
                    .map(serde_json::from_str)
                    .collect::<Result<_, _>>()
                    .map_err(|e| e.to_string())?;
                if steps.is_empty() {
                    return Err("No actions recorded; use record:cancel to discard".into());
                }
                let params: Vec<_> = steps
                    .iter()
                    .filter_map(|step| variable(&step["text"]))
                    .collect();
                write_new(&target, json!(steps).to_string().as_bytes())?;
                fs::remove_file(path).map_err(|e| e.to_string())?;
                return Ok(json!({"saved":args["name"],"steps":steps.len(),"variables":params}));
            }
            _ => return Err("record: start, stop or cancel".into()),
        }
        return Ok(json!({"record":record}));
    }
    let mut steps: Vec<Value> = match (args.get("name"), args.get("steps")) {
        (Some(name), None) => {
            let bytes = fs::read(flow_path(&flows, name)?).map_err(|e| e.to_string())?;
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
        }
        (None, Some(Value::Array(steps))) => steps.clone(),
        _ => return Err("Supply either steps or a saved workflow name".into()),
    };
    let save = args
        .get("save")
        .map(|name| flow_path(&flows, name))
        .transpose()?;
    prepare(&mut steps, &args["vars"], save.is_some())?;
    if let Some(path) = save {
        if !args["steps"].is_array() {
            return Err("save requires steps".into());
        }
        write_new(&path, args["steps"].to_string().as_bytes())?;
    }

    let start = Instant::now();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let report = dir.join(format!("report-{}.json", stamp.as_nanos()));
    let error_logs = |query: &Value| {
        let mut filter = json!({"since":stamp.as_millis(),"level":"error"});
        if let Some(pkg) = query.get("package") {
            filter["package"] = pkg.clone();
        }
        bridge::step(serial, "logs", &filter)
    };
    let mut result = json!({"ok":true,"total":steps.len(),"passed":0});
    let mut timeline = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let tool = step["tool"].as_str().unwrap();
        let now = Instant::now();
        let outcome = if tool == "assert_no_crash" {
            error_logs(step).and_then(|v| screen_for_crashes(&v).map(|_| v))
        } else {
            bridge::step(serial, tool, step)
        };
        let mut entry = json!({"tool":tool,"ok":outcome.is_ok(),"ms":now.elapsed().as_millis()});
        if let Ok(v) = &outcome {
            if i + 1 == steps.len()
                && matches!(
                    tool,
                    "snapshot" | "screenshot" | "performance" | "debug" | "logs"
                )
            {
                result["output"] = v.clone();
            }
            for field in ["path", "artifact", "crashes", "errors", "truncated_window"] {
                if let Some(value) = v.get(field) {
                    entry[field] = value.clone();
                }
            }
        }
        timeline.push(entry);
        if let Err(error) = outcome {
            result["ok"] = json!(false);
            result["failedStep"] = json!(i + 1);
            result["error"] = json!(error);
            if args["evidence"] == true {
                result["screenshot"] = match bridge::step(serial, "screenshot", &json!({})) {
                    Ok(v) => v["path"].clone(),
                    Err(_) => json!("unavailable"),
                };
                result["logs"] = match error_logs(args) {
                    Ok(v) => json!({"artifact":v["artifact"],"crashes":v["crashes"],
                        "errors":v["errors"],"truncated_window":v["truncated_window"]}),
                    Err(_) => json!("unavailable"),
                };
            }
            break;
        }
        result["passed"] = json!(i + 1);
    }
    result["ms"] = json!(start.elapsed().as_millis());
    let data = json!({"started_ms":stamp.as_millis(),"ms":result["ms"],"total":steps.len(),
        "ok":result["ok"],"steps":timeline,"screenshot":result["screenshot"],"logs":result["logs"]});
    match write_new(&report, data.to_string().as_bytes()) {
        Ok(()) => result["report"] = json!(report),
        Err(e) => result["reportError"] = json!(e),
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_uses_placeholders_and_never_replays_a_literal_fill() {
        let args = json!({"type":"fill","target":"Username","text":"private","serial":"device"});
        let mut step = recording_step("action", &args, 3).unwrap();
        assert_eq!(
            step,
            json!({"tool":"action","type":"fill","target":"Username","text":"${INPUT_3}"})
        );
        assert!(prepare(std::slice::from_mut(&mut step), &Value::Null, false).is_err());
        let vars = json!({"INPUT_3":"value with spaces"});
        prepare(std::slice::from_mut(&mut step), &vars, false).unwrap();
        assert_eq!(step["text"], vars["INPUT_3"]);
        assert!(prepare(&mut [step], &vars, true).is_err());
        let secret = recording_step(
            "action",
            &json!({"type":"fill","secret":"PIN","text":"1234"}),
            4,
        );
        assert_eq!(
            secret,
            Some(json!({"tool":"action","type":"fill","secret":"PIN"}))
        );
    }

    #[test]
    fn preflight_blocks_path_escape_recursion_and_unknown_steps() {
        for name in ["", "../test", "folder\\evil", "driver:stream"] {
            assert!(flow_path(Path::new("."), &json!(name)).is_err());
        }
        for tool in ["run", "session", "shell", ""] {
            assert!(prepare(&mut [json!({"tool":tool})], &Value::Null, false).is_err());
        }
    }

    #[test]
    fn incomplete_log_coverage_does_not_pass() {
        assert!(screen_for_crashes(&json!({"crashes":0,"truncated_window":false})).is_ok());
        assert!(screen_for_crashes(&json!({"crashes":1,"truncated_window":false})).is_err());
        assert!(screen_for_crashes(&json!({"crashes":0,"truncated_window":true})).is_err());
    }
}
