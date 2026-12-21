use crate::{diagnostics, inspector, state, workflow};
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Result<T = Value> = std::result::Result<T, String>;
fn err(e: impl ToString) -> String {
    e.to_string()
}
pub fn dir(serial: &str) -> PathBuf {
    state::dir(serial)
}
pub fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn adb(serial: &str, args: &[&str]) -> Result<Vec<u8>> {
    command(serial, args, None)
}
pub fn input(serial: &str, script: &str) -> Result<Vec<u8>> {
    // Keep typed text off the Windows process command line.
    command(serial, &["shell", "-T", "sh"], Some(script))
}
fn command(serial: &str, args: &[&str], input: Option<&str>) -> Result<Vec<u8>> {
    let mut c = Command::new(state::tool("adb"));
    if !serial.is_empty() {
        c.args(["-s", serial]);
    }
    let mut child = c
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(err)?;
    fn drain(reader: impl Read + Send + 'static) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
        thread::spawn(move || {
            let mut data = Vec::new();
            reader.take(32 * 1024 * 1024 + 1).read_to_end(&mut data)?;
            Ok(data)
        })
    }
    let out = drain(child.stdout.take().unwrap());
    let errors = drain(child.stderr.take().unwrap());
    let writer = input.map(|script| {
        let mut stdin = child.stdin.take().unwrap();
        let data = script.to_owned();
        thread::spawn(move || writeln!(stdin, "{data}"))
    });
    let start = Instant::now();
    let timeout = if matches!(args.first(), Some(&"install" | &"push" | &"pull")) {
        180
    } else {
        25
    };
    loop {
        if let Some(status) = child.try_wait().map_err(err)? {
            if let Some(writer) = writer {
                writer
                    .join()
                    .map_err(|_| "ADB input failed")?
                    .map_err(err)?;
            }
            let output = out.join().map_err(|_| "ADB output")?.map_err(err)?;
            let stderr = errors.join().map_err(|_| "ADB stderr")?.map_err(err)?;
            if output.len() > 32 * 1024 * 1024 {
                return Err("ADB output exceeded 32 MiB".into());
            }
            if status.success() {
                return Ok(output);
            }
            let message =
                String::from_utf8_lossy(if stderr.is_empty() { &output } else { &stderr });
            return Err(format!(
                "adb {status}: {}",
                message.chars().take(400).collect::<String>()
            ));
        }
        if start.elapsed() > Duration::from_secs(timeout) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("ADB timeout".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}
fn text(serial: &str, args: &[&str]) -> Result<String> {
    adb(serial, args).map(|b| String::from_utf8_lossy(&b).trim().to_string())
}
fn devices(include_ip: bool) -> Result<Vec<Value>> {
    let list = text("", &["devices", "-l"])?;
    Ok(list
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let id = parts.next()?;
            let status = parts.next()?;
            let model = parts.find_map(|x| x.strip_prefix("model:"));
            let ip = if include_ip && status == "device" {
                text(id, &["shell", "ip", "-o", "-4", "addr", "show", "wlan0"])
                    .ok()
                    .and_then(|s| {
                        s.split("inet ")
                            .nth(1)?
                            .split('/')
                            .next()
                            .map(str::to_string)
                    })
            } else {
                None
            };
            Some(json!({"serial":id,"state":status,"model":model,"ip":ip}))
        })
        .collect())
}
fn required<'a>(a: &'a Value, key: &str) -> Result<&'a str> {
    a[key]
        .as_str()
        .filter(|x| !x.is_empty())
        .ok_or_else(|| format!("Missing {key}"))
}
fn profile() -> String {
    env::var("RAS_PROFILE").unwrap_or("automation".into())
}
fn developer() -> Result<()> {
    if profile() == "developer" {
        Ok(())
    } else {
        Err("Requires RAS_PROFILE=developer".into())
    }
}
fn package(a: &Value) -> Result<&str> {
    let p = required(a, "package")?;
    if p.len() > 255
        || !p.starts_with(|c: char| c.is_ascii_alphabetic())
        || !p
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b))
    {
        return Err("Invalid package".into());
    }
    Ok(p)
}
fn foreground(s: &str) -> Result<String> {
    let focus = text(
        s,
        &["shell", "dumpsys window | grep -m 1 'mCurrentFocus=Window'"],
    )?;
    focus
        .split_whitespace()
        .find_map(|part| part.split_once('/').map(|(p, _)| p.to_string()))
        .ok_or("No focused app".into())
}
fn app(s: &str, a: &Value) -> Result {
    let op = required(a, "action")?;
    if op == "current" {
        return Ok(json!({"package":foreground(s)?}));
    }
    if op == "list" {
        let list = text(s, &["shell", "pm", "list", "packages"])?;
        let q = a["query"].as_str().unwrap_or("").to_lowercase();
        let matches: Vec<_> = list
            .lines()
            .filter_map(|l| l.strip_prefix("package:"))
            .filter(|p| p.to_lowercase().contains(&q))
            .collect();
        return Ok(
            json!({"total":matches.len(),"packages":matches.iter().skip(a["offset"].as_u64().unwrap_or(0) as usize).take(50).collect::<Vec<_>>()}),
        );
    }
    if op == "install" {
        developer()?;
        let path = fs::canonicalize(required(a, "path")?).map_err(err)?;
        if !path.is_file()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("apk"))
        {
            return Err("Expected .apk".into());
        }
        return Ok(
            json!({"install":text(s,&["install","-r",path.to_str().ok_or("Invalid path")?])?}),
        );
    }
    let p = package(a)?;
    match op {
        "launch" => {
            let activity = text(
                s,
                &[
                    "shell",
                    "cmd",
                    "package",
                    "resolve-activity",
                    "--brief",
                    "-a",
                    "android.intent.action.MAIN",
                    "-c",
                    "android.intent.category.LAUNCHER",
                    p,
                ],
            )?;
            let target = activity
                .lines()
                .last()
                .filter(|l| l.starts_with(&format!("{p}/")))
                .ok_or("No launcher activity")?;
            let result = text(
                s,
                &["shell", &format!("am start -W -n {}", shell_quote(target))],
            )?;
            if result.contains("Error:") || !result.contains("Status: ok") {
                return Err(result);
            }
            Ok(json!({"launched":target}))
        }
        "stop" => {
            text(s, &["shell", "am", "force-stop", p])?;
            Ok(json!({"stopped":p}))
        }
        "info" => {
            let info = text(s, &["shell", "dumpsys", "package", p])?;
            let version = info
                .lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix("versionName="))
                .ok_or("Package not installed")?;
            Ok(json!({"package":p,"version":version,"pid":text(s,&["shell","pidof",p]).ok()}))
        }
        _ => Err("Unknown app action".into()),
    }
}
fn files(s: &str, a: &Value) -> Result {
    developer()?;
    let p = required(a, "remote")?;
    if !p.starts_with("/sdcard/") || p.split('/').any(|x| x == "..") || p.contains(['\n', '\r']) {
        return Err("Use /sdcard/...".into());
    }
    match required(a, "action")? {
        "list" => Ok(
            json!({"items":text(s,&["shell",&format!("ls -1 {}",shell_quote(p))])?.lines().take(100).collect::<Vec<_>>()}),
        ),
        "push" => {
            let file = fs::canonicalize(required(a, "path")?).map_err(err)?;
            if !file.is_file() {
                return Err("File expected".into());
            }
            text(s, &["push", file.to_str().ok_or("Invalid path")?, p])?;
            Ok(json!({"uploaded":p}))
        }
        "pull" => {
            let path = dir(s).join(format!("download-{}", now()));
            text(s, &["pull", p, path.to_str().ok_or("Invalid path")?])?;
            Ok(json!({"downloaded":path}))
        }
        _ => Err("Unknown files action".into()),
    }
}
fn read_json(path: PathBuf) -> Result {
    serde_json::from_slice(&fs::read(path).map_err(err)?).map_err(err)
}
fn session(s: &str, a: &Value) -> Result {
    let d = dir(s);
    match a["action"].as_str().unwrap_or("status") {
        "inspector_stop" => {
            crate::persistent::stop(s).map_err(err)?;
            Ok(json!({"inspector":"stopped"}))
        }
        "status" | "resume" => Ok(
            json!({"serial":s,"profile":profile(),"lease":read_json(d.join("lease.json")).ok(),"last":read_json(d.join("last.json")).ok(),"dir":d,"paused":d.join("paused").exists(),"stopped":d.join("stopped").exists()}),
        ),
        "read" | "history" => {
            let name = if a["action"] == "history" {
                "events.jsonl"
            } else {
                required(a, "name")?
            };
            if !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || ![".txt", ".log", ".json", ".jsonl", ".xml"]
                    .iter()
                    .any(|ext| name.ends_with(ext))
            {
                return Err("Invalid artifact".into());
            }
            if !d.join(name).is_file() {
                return Err("Artifact not found".into());
            }
            let mut f = File::open(d.join(name)).map_err(err)?;
            let total = f.metadata().map_err(err)?.len();
            let offset = a["offset"].as_u64().unwrap_or(if a["action"] == "history" {
                total.saturating_sub(3000)
            } else {
                0
            });
            f.seek(SeekFrom::Start(offset)).map_err(err)?;
            let mut buf = vec![0; 8192];
            let count = f.read(&mut buf).map_err(err)?;
            let count = match std::str::from_utf8(&buf[..count]) {
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                _ => count,
            };
            Ok(
                json!({"text":String::from_utf8_lossy(&buf[..count]),"offset":offset,"next":offset+count as u64,"total":total}),
            )
        }
        _ => Err("Unknown session action".into()),
    }
}
fn writes(tool: &str, a: &Value) -> bool {
    match tool {
        "run" => a["list"] != true,
        "app" => !matches!(a["action"].as_str(), Some("list" | "info" | "current")),
        "action" => !matches!(
            a["type"].as_str(),
            Some("assert_visible" | "assert_text" | "assert_template")
        ),
        "files" => a["action"] == "push",
        _ => false,
    }
}
pub(crate) fn check(s: &str) -> Result<()> {
    let d = dir(s);
    if d.join("stopped").exists() || d.join("paused").exists() {
        return Err("Device paused or stopped by operator".into());
    }
    Ok(())
}
pub fn step(s: &str, tool: &str, a: &Value) -> Result {
    check(s)?;
    if matches!(tool, "action" | "snapshot" | "wait" | "screenshot")
        && !(tool == "wait" && a["condition"] == "log")
    {
        if let Ok(allowed) = env::var("RAS_PACKAGES") {
            let current = foreground(s)?;
            if !allowed.split(',').any(|v| v.trim() == current) {
                return Err("Foreground app outside RAS_PACKAGES".into());
            }
        }
    }
    if let Ok(allowed) = env::var("RAS_PACKAGES") {
        if matches!(tool, "app" | "logs" | "debug" | "performance")
            || (tool == "snapshot" && a["backend"] == "webview")
            || (tool == "wait" && a["condition"] == "log")
        {
            let p = package(a)?;
            if !allowed.split(',').any(|v| v.trim() == p)
                || (tool == "app"
                    && !matches!(a["action"].as_str(), Some("launch" | "stop" | "info")))
            {
                return Err("Not permitted in package-scoped session".into());
            }
        }
    }
    if writes(tool, a) {
        if profile() == "observe" {
            return Err("Read only".into());
        }
        let time = now();
        let info = json!({"tool":tool,"action":a["type"].as_str().or(a["action"].as_str()).unwrap_or(""),"id":format!("A{time}"),"since":time});
        fs::write(dir(s).join("last.json"), info.to_string()).map_err(err)?;
    }
    match tool {
        "snapshot" if a["backend"] == "webview" => {
            developer()?;
            let pkg = package(a)?;
            if foreground(s)? != pkg {
                return Err("WebView package is not in foreground".into());
            }
            let exe = env::current_exe().map_err(err)?;
            let mut script = exe.parent().unwrap().join("tools/webview.mjs");
            if !script.is_file() && exe.ancestors().any(|p| p.ends_with("target")) {
                script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/webview.mjs");
            }
            let out = Command::new("node")
                .arg(script)
                .arg(state::tool("adb"))
                .args([s, pkg])
                .stdin(Stdio::null())
                .output()
                .map_err(|_| "WebView requires Node 22+")?;
            if !out.status.success() {
                return Err("WebView unavailable: use one debug-enabled page on Node 22+".into());
            }
            serde_json::from_slice(&out.stdout).map_err(err)
        }
        "wait" if a["condition"] == "log" => {
            let needle = required(a, "target")?;
            let start = Instant::now();
            let timeout =
                Duration::from_millis(a["timeout_ms"].as_u64().unwrap_or(10000).min(120000));
            let mut query = a.clone();
            if query.get("since").is_none() {
                query["since"] = json!(now())
            }
            if query.get("level").is_none() {
                query["level"] = json!("info")
            }
            loop {
                check(s)?;
                let mut args = query.clone();
                resolve_since(s, &mut args)?;
                if diagnostics::contains(s, &args, needle)? {
                    return Ok(json!({"ok":true,"elapsed_ms":start.elapsed().as_millis()}));
                }
                if start.elapsed() >= timeout {
                    return Err("Timeout waiting for log".into());
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
        "screenshot" if a["mode"] == "preview" => {
            let stamp = now();
            let request = dir(s).join("preview.request");
            let path = dir(s).join(format!("shot-{stamp}.png"));
            fs::write(&request, stamp.to_string()).map_err(err)?;
            for _ in 0..25 {
                thread::sleep(Duration::from_millis(20));
                if !request.exists() && path.is_file() {
                    return Ok(json!({"source":"live-grid","width":216,"height":384,"path":path}));
                }
            }
            let _ = fs::remove_file(request);
            inspector::call(s, tool, &json!({"mode":"thumbnail"}))
        }
        "action" if a.get("secret").is_some() => {
            let key = required(a, "secret")?;
            if a["type"] != "fill" || !key.bytes().all(|x| x.is_ascii_alphanumeric() || x == b'_') {
                return Err("Invalid fill secret".into());
            }
            let mut args = a.clone();
            args["text"] = Value::String(
                env::var(format!("RAS_SECRET_{key}")).map_err(|_| "Secret unavailable")?,
            );
            inspector::call(s, tool, &args)
                .map(|_| json!({"filled":true}))
                .map_err(|_| "Secret fill failed".into())
        }
        "snapshot" | "action" | "wait" | "screenshot" => inspector::call(s, tool, a),
        "logs" | "debug" | "performance" => {
            let mut args = a.clone();
            resolve_since(s, &mut args)?;
            diagnostics::call(s, tool, &args)
        }
        "app" => app(s, a),
        "files" => files(s, a),
        "session" => session(s, a),
        _ => Err(format!("Unknown step: {tool}")),
    }
}

fn resolve_since(s: &str, a: &mut Value) -> Result<()> {
    if a["since"] == "last_action" {
        a["since"] = read_json(dir(s).join("last.json"))?["since"].clone();
    }
    if let Some(id) = a["since"].as_str().and_then(|x| x.strip_prefix('A')) {
        a["since"] = json!(id.parse::<u64>().map_err(err)?);
    }
    Ok(())
}

fn lock(d: &std::path::Path) -> Result<File> {
    fs::create_dir_all(d).map_err(err)?;
    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(d.join("command.lock"))
        .map_err(err)?;
    f.try_lock()
        .map_err(|_| "Device busy; retry when active command finishes")?;
    Ok(f)
}

fn expire_artifacts(dir: &std::path::Path, days: u64) -> Result<()> {
    let marker = dir.join("retention.checked");
    let age = |path: &std::path::Path| {
        fs::symlink_metadata(path)
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok()?.elapsed().ok())
            .unwrap_or_default()
            .as_secs()
    };
    if marker.exists() && age(&marker) < 3600 {
        return Ok(());
    }
    for item in fs::read_dir(dir).map_err(err)? {
        let path = item.map_err(err)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let generated = [
            ("shot-", ".png"),
            ("result-", ".json"),
            ("report-", ".json"),
            ("L", ".json"),
        ]
        .iter()
        .any(|(prefix, suffix)| {
            name.strip_prefix(prefix)
                .and_then(|v| v.strip_suffix(suffix))
                .is_some_and(|id| id.parse::<u128>().is_ok())
        });
        if (generated || name == "baseline.png") && age(&path) > days.saturating_mul(86400) {
            fs::remove_file(path).map_err(err)?;
        }
    }
    fs::write(marker, []).map_err(err)
}

pub struct Client {
    id: String,
    selected: Option<String>,
    persistent: bool,
}
impl Client {
    pub fn new(server: bool) -> Self {
        let name = env::var("RAS_SESSION").ok().filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        });
        Self {
            id: name
                .clone()
                .unwrap_or_else(|| format!("ras-{}-{}", std::process::id(), now())),
            selected: None,
            persistent: server || name.is_some(),
        }
    }
    fn invoke(&self, s: &str, tool: &str, a: &Value) -> Result {
        let d = dir(s);
        let _lock = lock(&d)?;
        if let Some(days) = env::var("RAS_RETENTION_DAYS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v > 0)
        {
            expire_artifacts(&d, days)?;
        }
        let budget = match a.get("max_bytes") {
            None => usize::MAX,
            Some(v) => v
                .as_u64()
                .filter(|n| *n >= 512)
                .ok_or("max_bytes must be at least 512")? as usize,
        };
        let write = writes(tool, a);
        let lease = d.join("lease.json");
        let owner = if lease.exists() {
            read_json(lease.clone())?
        } else {
            Value::Null
        };
        let mine = owner["session"] == self.id;
        let active = owner["expires"].as_u64().unwrap_or(0) > now() / 1000;
        if tool == "session" && a["action"] == "inspector_stop" && !mine && active {
            return Err("Lease owned by another client".into());
        }
        if tool == "session" && a["action"] == "release" {
            if !mine && active {
                return Err("Lease owned by another client".into());
            }
            if lease.exists() {
                fs::remove_file(lease).map_err(err)?;
            }
            return Ok(json!({"released":true}));
        }
        if tool != "session" {
            check(s)?;
        }
        if write {
            if profile() == "observe" {
                return Err("Read only".into());
            }
            if !mine && active {
                return Err(format!("Device leased by {}", owner["session"]));
            }
            if self.persistent {
                fs::write(
                    &lease,
                    json!({"session":self.id,"expires":now()/1000+120}).to_string(),
                )
                .map_err(err)?;
            }
        }
        let result = if tool == "run" {
            workflow::call(s, a)
        } else if tool == "session" {
            session(s, a)
        } else {
            step(s, tool, a)
        };
        let result = result.map(|mut v| {
            if write && matches!(tool, "action" | "app" | "files") && v.is_object() {
                if let Ok(last) = read_json(d.join("last.json")) {
                    v["id"] = last["id"].clone();
                }
            }
            if matches!(tool, "action" | "app" | "wait") && v.is_object() {
                if let Err(e) = workflow::record(s, tool, a) {
                    v["record_warning"] = json!(e);
                }
            }
            if tool == "session" && v.is_object() {
                v["client"] = json!(self.id);
            }
            v
        });
        let result=result.and_then(|v|{
            let data=v.to_string();
            if data.len()<=budget{return Ok(v)}
            let name=format!("result-{}.json",now());
            fs::write(d.join(&name),&data).map_err(err)?;
            let mut result=json!({"ok":v["ok"]!=false,"truncated":true,"artifact":name,"total":data.len(),"raw_bytes":v["raw_bytes"].as_u64().unwrap_or(data.len() as u64)});
            let end=data.floor_char_boundary((budget-192)/2);
            result["preview"]=json!(&data[..end]);
            if result.to_string().len()>budget{result.as_object_mut().unwrap().remove("preview");}
            Ok(result)
        });
        let bytes = result.as_ref().map(|v| v.to_string().len()).unwrap_or(0);
        let value = result.as_ref().ok();
        let summary = a["type"]
            .as_str()
            .or(a["action"].as_str())
            .or(a["mode"].as_str())
            .filter(|s| s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_'));
        let event = json!({"ts":now()/1000,"session":self.id,"tool":tool,"summary":summary,
            "ok":value.is_some_and(|v|v["ok"]!=false),"bytes":bytes,
            "raw_bytes":value.and_then(|v|v["raw_bytes"].as_u64()),"report":value.map(|v|&v["report"])});
        if let Ok(mut f) = OpenOptions::new()
            .append(true)
            .create(true)
            .open(d.join("events.jsonl"))
        {
            let _ = writeln!(f, "{event}");
        }
        result
    }
    pub fn call(&mut self, tool: &str, a: &Value) -> Result {
        if !a.is_object() {
            return Err("Expected JSON object".into());
        }
        if !matches!(profile().as_str(), "observe" | "automation" | "developer") {
            return Err("Invalid RAS_PROFILE".into());
        }
        if tool == "device" && a["action"] == "connect" {
            if profile() == "observe" {
                return Err("Read only".into());
            }
            let endpoint = required(a, "endpoint")?
                .parse::<std::net::SocketAddr>()
                .map_err(err)?;
            let result = text("", &["connect", &endpoint.to_string()])?;
            if !result.starts_with("connected to ") && !result.starts_with("already connected to ")
            {
                return Err(result);
            }
        }
        if let Some(list) = a.get("devices") {
            let list = list
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= 16)
                .ok_or("Expected 1-16 device serials")?;
            if tool != "run"
                || a.get("save").is_some()
                || a.get("record").is_some()
                || a.get("device").is_some()
                || a.get("list").is_some()
            {
                return Err("Multi-device supports run steps or replay".into());
            }
            let online = devices(false)?;
            let mut ids = Vec::new();
            for id in list {
                let id = id.as_str().ok_or("Invalid serial")?;
                if ids.contains(&id)
                    || !online
                        .iter()
                        .any(|d| d["serial"] == id && d["state"] == "device")
                {
                    return Err("Duplicate/offline device".into());
                }
                ids.push(id);
            }
            let mut results = json!({});
            for group in ids.chunks(3) {
                thread::scope(|scope| {
                    let client = &*self;
                    let jobs: Vec<_> = group
                        .iter()
                        .map(|&s| (s, scope.spawn(move || client.invoke(s, tool, a))))
                        .collect();
                    for (id, job) in jobs {
                        results[id] = job
                            .join()
                            .unwrap_or_else(|_| Err("Worker failure".into()))
                            .unwrap_or_else(|e| json!({"ok":false,"error":e}));
                    }
                });
            }
            return Ok(
                json!({"ok":results.as_object().unwrap().values().all(|v|v["ok"]!=false),"devices":results}),
            );
        }
        if tool == "device" && a["action"] != "select" {
            if !matches!(a["action"].as_str(), None | Some("list" | "connect")) {
                return Err("Unknown device action".into());
            }
            return Ok(json!({"devices":devices(true)?,"selected":self.selected,"client":self.id}));
        }
        // An already selected transport is pinned. A disconnected channel must not switch devices.
        if matches!(tool, "snapshot" | "wait" | "action" | "screenshot") {
            if let Some(id) = self.selected.as_deref() {
                if a.get("device").is_none() || a["device"] == id {
                    return self.invoke(id, tool, a);
                }
            }
        }
        let requested = if a.get("device").is_some() {
            Some(required(a, "device")?)
        } else {
            self.selected.as_deref()
        };
        let serial = {
            let mut list =
                devices(requested.is_some_and(|s| s.parse::<std::net::IpAddr>().is_ok()))?;
            list.retain(|v| {
                v["state"] == "device" && requested.is_none_or(|r| v["serial"] == r || v["ip"] == r)
            });
            if list.len() != 1 {
                return Err("Specify one online device by serial or IP".into());
            }
            list[0]["serial"].as_str().unwrap().to_string()
        };
        if tool == "device" {
            self.selected = Some(serial.clone());
            return Ok(json!({"selected":serial}));
        }
        self.invoke(&serial, tool, a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retention_only_removes_generated_expired_files() {
        let d = env::temp_dir().join(format!("ras-retention-{}-{}", std::process::id(), now()));
        fs::create_dir(&d).unwrap();
        for name in ["shot-123.png", "shot-example.png", "lease.json"] {
            File::create_new(d.join(name))
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(172800))
                .unwrap();
        }
        File::create_new(d.join("L12.json")).unwrap();
        expire_artifacts(&d, 1).unwrap();
        assert!(!d.join("shot-123.png").exists());
        for name in [
            "shot-example.png",
            "lease.json",
            "L12.json",
            "retention.checked",
        ] {
            fs::remove_file(d.join(name)).unwrap();
        }
        fs::remove_dir(d).unwrap();
    }
    #[test]
    fn guards() {
        assert!(package(&json!({"package":"foo;id"})).is_err());
        assert!(writes("app", &json!({"action":"launch"})));
        assert!(!writes("app", &json!({"action":"list"})));
        assert!(session("test", &json!({"action":"read","name":"../settings.json"})).is_err());
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }
}
