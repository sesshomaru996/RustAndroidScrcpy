use crate::{adb::Device, card, state, MUTED, TEAL};
use eframe::egui::{Button, Color32, ComboBox, RichText, ScrollArea, Ui};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub struct Dashboard {
    serial: String,
    last_read: Option<Instant>,
    events: Vec<Value>,
    lease: Option<Value>,
    paused: bool,
    stopped: bool,
    errors_only: bool,
    notice: String,
}

fn tail(dir: &Path) -> io::Result<Vec<Value>> {
    let mut file = File::open(dir.join("events.jsonl"))?;
    let offset = file.metadata()?.len().saturating_sub(65536);
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    file.take(65536).read_to_end(&mut buf)?;
    Ok(buf
        .split(|&b| b == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice(line).ok())
        .take(100)
        .collect())
}

fn report_steps(dir: &Path, path: &str) -> Option<Value> {
    let name = Path::new(path).file_name()?.to_str()?;
    name.strip_prefix("report-")?
        .strip_suffix(".json")?
        .parse::<u128>()
        .ok()?;
    let file = File::open(dir.join(name)).ok()?;
    let mut report: Value = serde_json::from_reader(file.take(1024 * 1024)).ok()?;
    report.as_object_mut()?.remove("steps")
}

fn control(dir: &Path, action: &str, expected_lease: Option<&Value>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    match action {
        "Pause" => fs::write(dir.join("paused"), []),
        "Resume" => fs::remove_file(dir.join("paused")),
        "Stop" => fs::write(dir.join("stopped"), []),
        "Enable" => fs::remove_file(dir.join("stopped")),
        "Release lease" => {
            let file = File::options()
                .create(true)
                .write(true)
                .truncate(false)
                .open(dir.join("command.lock"))?;
            file.try_lock().map_err(|_| {
                io::Error::other("Command active. Wait for it to finish before releasing.")
            })?;
            let lease: Value = serde_json::from_reader(File::open(dir.join("lease.json"))?)?;
            if expected_lease != Some(&lease) {
                return Err(io::Error::other(
                    "Lease changed. Check the session before releasing.",
                ));
            }
            fs::remove_file(dir.join("lease.json"))
        }
        "Open artifacts" => std::process::Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .map(|_| ()),
        _ => Err(io::Error::other("Unknown action")),
    }
}

impl Dashboard {
    pub fn ui(&mut self, ui: &mut Ui, devices: &[Device]) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Connect an AI");
            let Ok(exe)=std::env::current_exe() else{return};
            let ras=exe.with_file_name("ras.exe");
            if !ras.is_file(){
                ui.colored_label(MUTED,"Build ras.exe alongside the desktop app.");
                return
            }
            if ui.button("Copy Codex TOML").clicked(){
                let path=Value::String(ras.to_string_lossy().into_owned());
                ui.ctx().copy_text(format!("[mcp_servers.rust_android_scrcpy]\ncommand = {path}\nargs = [\"mcp\", \"--stdio\"]\ntool_timeout_sec = 180"));
            }
            if ui.button("Copy MCP JSON").clicked(){
                ui.ctx().copy_text(serde_json::json!({"mcpServers":{"rust_android_scrcpy":{"command":ras,"args":["mcp","--stdio"]}}}).to_string());
            }
        });
        ui.separator();
        let mut online = devices.iter().filter(|d| d.state == "device");
        let Some(first) = online.next() else {
            ui.label("Connect a device to manage its automation sessions.");
            if ui.button("Open artifacts").clicked() {
                self.notice = control(&state::root().join("automation"), "Open artifacts", None)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default();
            }
            ui.label(&self.notice);
            return;
        };
        let before = self.serial.clone();
        if !devices
            .iter()
            .any(|d| d.serial == self.serial && d.state == "device")
        {
            self.serial.clone_from(&first.serial);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Device");
            ComboBox::from_id_salt("ai-device")
                .selected_text(&self.serial)
                .show_ui(ui, |ui| {
                    for d in std::iter::once(first).chain(online) {
                        ui.selectable_value(&mut self.serial, d.serial.clone(), &d.serial);
                    }
                });
            ui.colored_label(MUTED, "Local CLI & MCP sessions");
        });
        if self.serial != before {
            self.last_read = None;
            self.notice.clear();
        }
        let dir = state::dir(&self.serial);
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if self
            .last_read
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.paused = dir.join("paused").exists();
            self.stopped = dir.join("stopped").exists();
            self.lease = fs::read(dir.join("lease.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            self.events = tail(&dir).unwrap_or_else(|e| {
                if e.kind() != io::ErrorKind::NotFound {
                    self.notice = e.to_string();
                }
                vec![]
            });
            self.last_read = Some(Instant::now());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        ScrollArea::vertical().id_salt("automation").show(ui, |ui| {
            self.controls(ui, &dir, now);
            self.history(ui, &dir, now);
        });
    }

    fn controls(&mut self, ui: &mut Ui, dir: &Path, now: u64) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let (color, state) = if self.stopped {
                    (Color32::DARK_RED, "Stopped")
                } else if self.paused {
                    (MUTED, "Paused")
                } else {
                    (TEAL, "Enabled")
                };
                ui.label(RichText::new(state).strong().color(color));
                if let Some(lease) = &self.lease {
                    let secs = lease["expires"]
                        .as_u64()
                        .unwrap_or_default()
                        .saturating_sub(now);
                    let owner = lease["session"].as_str().unwrap_or("?");
                    ui.label(if secs > 0 {
                        format!("Lease: {owner} · {secs}s left")
                    } else {
                        format!("Expired lease: {owner}")
                    });
                } else {
                    ui.colored_label(MUTED, "No lease");
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (label, enabled) in [
                    (if self.paused { "Resume" } else { "Pause" }, !self.stopped),
                    (if self.stopped { "Enable" } else { "Stop" }, true),
                    ("Release lease", self.lease.is_some()),
                    ("Open artifacts", true),
                ] {
                    if ui.add_enabled(enabled, Button::new(label)).clicked() {
                        self.notice = control(dir, label, self.lease.as_ref())
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or_default();
                        self.last_read = None;
                    }
                }
            });
            ui.small(
                "Controls apply at command boundaries. In-flight ADB operations can still finish.",
            );
            if !self.notice.is_empty() {
                ui.colored_label(Color32::DARK_RED, &self.notice);
            }
        });
    }

    fn history(&mut self, ui: &mut Ui, dir: &Path, now: u64) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut raw = 0.;
            let mut returned = 0.;
            for event in &self.events {
                if let (Some(input), Some(output)) =
                    (event["raw_bytes"].as_f64(), event["bytes"].as_f64())
                {
                    if input > 0. {
                        raw += input;
                        returned += output;
                    }
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("Recent activity ({})", self.events.len()));
                ui.checkbox(&mut self.errors_only, "Errors only");
                if raw > 0. {
                    ui.colored_label(
                        TEAL,
                        format!(
                            "Output reduction: {:.0}% by bytes",
                            100. * (1. - returned / raw)
                        ),
                    );
                }
            });
            if self.events.is_empty() {
                ui.label("No activity recorded. Run ras.exe or connect a local MCP client.");
            }
            for event in &self.events {
                let ok = event["ok"].as_bool() == Some(true);
                if self.errors_only && ok {
                    continue;
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ok {
                        ui.colored_label(TEAL, "OK");
                    } else {
                        ui.colored_label(Color32::DARK_RED, "FAIL");
                    }
                    ui.strong(event["tool"].as_str().unwrap_or("?"));
                    ui.label(event["session"].as_str().unwrap_or("?"));
                    let age = now.saturating_sub(event["ts"].as_u64().unwrap_or(now));
                    ui.colored_label(MUTED, format!("{age}s ago"));
                    if let Some(n) = event["bytes"].as_u64() {
                        ui.small(format!("{n} B"));
                    }
                });
                if let Some(summary) = event["summary"].as_str().filter(|s| !s.is_empty()) {
                    ui.label(summary);
                }
                if let Some(path) = event["report"].as_str() {
                    ui.push_id(path, |ui| {
                        ui.collapsing("Workflow report", |ui| {
                            let steps = report_steps(dir, path);
                            if let Some(rows) = steps.as_ref().and_then(Value::as_array) {
                                for (index, step) in rows.iter().enumerate() {
                                    let outcome = if step["ok"] == true { "OK" } else { "FAIL" };
                                    let tool = step["tool"].as_str().unwrap_or("?");
                                    ui.label(format!(
                                        "{}. {tool} · {outcome} · {} ms",
                                        index + 1,
                                        step["ms"]
                                    ));
                                }
                            } else {
                                ui.label("Report unavailable.");
                            }
                        })
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn controls_and_recent_history() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("ras-dashboard-{}", std::process::id()));
        fs::create_dir(&dir)?;
        control(&dir, "Pause", None)?;
        control(&dir, "Stop", None)?;
        control(&dir, "Enable", None)?;
        assert!(dir.join("paused").exists() && !dir.join("stopped").exists());
        control(&dir, "Resume", None)?;
        let lease = serde_json::json!({});
        fs::write(dir.join("lease.json"), "{}")?;
        let lock = File::create(dir.join("command.lock"))?;
        lock.try_lock().unwrap();
        assert!(control(&dir, "Release lease", Some(&lease)).is_err());
        drop(lock);
        assert!(control(&dir, "Release lease", None).is_err());
        control(&dir, "Release lease", Some(&lease))?;
        fs::write(dir.join("report-12.json"), r#"{"steps":[{"tool":"wait"}]}"#)?;
        assert_eq!(
            report_steps(&dir, "report-12.json").unwrap()[0]["tool"],
            "wait"
        );
        fs::write(dir.join("events.jsonl"), "{\"ts\":1}\n{\"ts\":2}\n{")?;
        assert_eq!(tail(&dir)?[0]["ts"], 2);
        fs::remove_dir_all(dir)
    }
}
