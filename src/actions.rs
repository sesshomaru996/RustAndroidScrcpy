use eframe::egui::{self, RichText, ScrollArea, Ui};
use std::{
    ffi::OsString,
    path::PathBuf,
    process::Output,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Files,
    Apps,
    Controls,
    Shell,
}

struct RemoteEntry {
    name: String,
    directory: bool,
}

enum JobResult {
    Message(String),
    Files(String, Vec<RemoteEntry>, String),
    Apps(Vec<String>),
}

type TaskResult = Result<JobResult, String>;

pub struct Actions {
    serial: String,
    page: Page,
    remote_dir: String,
    path_input: String,
    entries: Vec<RemoteEntry>,
    selected_file: Option<String>,
    packages: Vec<String>,
    app_filter: String,
    shell_command: String,
    output: String,
    pending: Option<Receiver<TaskResult>>,
    running: String,
}

impl Default for Actions {
    fn default() -> Self {
        Self {
            serial: String::new(),
            page: Page::default(),
            remote_dir: "/sdcard".into(),
            path_input: "/sdcard".into(),
            entries: Vec::new(),
            selected_file: None,
            packages: Vec::new(),
            app_filter: String::new(),
            shell_command: String::new(),
            output: String::new(),
            pending: None,
            running: String::new(),
        }
    }
}

impl Actions {
    pub fn ui(&mut self, ui: &mut Ui, serials: &[String]) {
        self.poll();
        let previous_serial = self.serial.clone();
        if self.pending.is_none() && !serials.contains(&self.serial) {
            self.serial = serials.first().cloned().unwrap_or_default();
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new("Target device").strong());
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                egui::ComboBox::from_id_salt("tools-device")
                    .selected_text(if self.serial.is_empty() {
                        "No connected device"
                    } else {
                        &self.serial
                    })
                    .width(230.0)
                    .show_ui(ui, |ui| {
                        for serial in serials {
                            ui.selectable_value(&mut self.serial, serial.clone(), serial);
                        }
                    });
            });
            if self.pending.is_some() {
                ui.spinner();
                ui.label(&self.running);
            }
        });

        if previous_serial != self.serial {
            self.remote_dir = "/sdcard".into();
            self.path_input = self.remote_dir.clone();
            self.entries.clear();
            self.selected_file = None;
            self.packages.clear();
            self.output.clear();
        }

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.page, Page::Files, "Files");
            ui.selectable_value(&mut self.page, Page::Apps, "Apps");
            ui.selectable_value(&mut self.page, Page::Controls, "Controls");
            ui.selectable_value(&mut self.page, Page::Shell, "Shell");
        });
        ui.separator();
        ui.add_space(8.0);

        let ready = self.pending.is_none() && serials.contains(&self.serial);
        if self.serial.is_empty() {
            ui.label("Connect an ADB device to use these tools.");
        }
        ui.add_enabled_ui(ready, |ui| match self.page {
            Page::Files => self.files_ui(ui),
            Page::Apps => self.apps_ui(ui, serials),
            Page::Controls => self.controls_ui(ui, serials),
            Page::Shell => self.shell_ui(ui),
        });

        ui.add_space(16.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Output").strong());
            if ui.small_button("Clear").clicked() {
                self.output.clear();
            }
        });
        let output = if self.output.is_empty() {
            "Command results will appear here."
        } else {
            &self.output
        };
        ScrollArea::vertical()
            .id_salt("tools-output")
            .max_height(220.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut &*output)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(4),
                );
            });
    }

    fn files_ui(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Device files").heading());
        ui.horizontal(|ui| {
            if ui.button("Up").clicked() {
                let parent = self
                    .remote_dir
                    .trim_end_matches('/')
                    .rsplit_once('/')
                    .map_or(
                        "/",
                        |(parent, _)| {
                            if parent.is_empty() {
                                "/"
                            } else {
                                parent
                            }
                        },
                    );
                self.list_files(ui, parent.to_owned());
            }
            let response =
                ui.add(egui::TextEdit::singleline(&mut self.path_input).desired_width(270.0));
            if ui.button("Go").clicked()
                || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                self.list_files(ui, self.path_input.clone());
            }
            if ui.button("Refresh").clicked() {
                self.list_files(ui, self.remote_dir.clone());
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Upload file…").clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    let directory = self.remote_dir.clone();
                    self.start(ui, "Uploading file…", move |serial| {
                        let destination = format!("{}/", directory.trim_end_matches('/'));
                        let message = run(
                            &serial,
                            vec!["push".into(), path.into_os_string(), destination.into()],
                        )?;
                        read_directory(&serial, directory, message.clone())
                            .or_else(|error| Ok(JobResult::Message(format!("{message}\n{error}"))))
                    });
                }
            }
            if ui
                .add_enabled(
                    self.selected_file.is_some(),
                    egui::Button::new("Download selected…"),
                )
                .clicked()
            {
                if let Some(name) = self.selected_file.clone() {
                    if let Some(path) = rfd::FileDialog::new().set_file_name(&name).save_file() {
                        let from = remote_join(&self.remote_dir, &name);
                        self.start(ui, "Downloading file…", move |serial| {
                            run(
                                &serial,
                                vec!["pull".into(), from.into(), path.into_os_string()],
                            )
                            .map(JobResult::Message)
                        });
                    }
                }
            }
            ui.label(format!("{} items", self.entries.len()));
        });
        ui.add_space(4.0);
        let mut navigate = None;
        ScrollArea::vertical()
            .id_salt("tools-files")
            .max_height(320.0)
            .show(ui, |ui| {
                if self.entries.is_empty() {
                    ui.label("Use Go or Refresh to load the directory.");
                }
                for entry in &self.entries {
                    let text = if entry.directory {
                        format!("{} /", entry.name)
                    } else {
                        entry.name.clone()
                    };
                    let response =
                        ui.selectable_label(self.selected_file.as_ref() == Some(&entry.name), text);
                    if response.clicked() {
                        self.selected_file = if entry.directory {
                            None
                        } else {
                            Some(entry.name.clone())
                        };
                    }
                    if entry.directory && response.clicked() {
                        navigate = Some(remote_join(&self.remote_dir, &entry.name));
                    }
                }
            });
        if let Some(path) = navigate {
            self.list_files(ui, path);
        }
    }

    fn apps_ui(&mut self, ui: &mut Ui, serials: &[String]) {
        ui.label(RichText::new("Installed apps").heading());
        ui.horizontal(|ui| {
            if ui.button("Refresh apps").clicked() {
                self.start(ui, "Loading installed apps…", |serial| {
                    let output = shell(&serial, "pm list packages -3")?;
                    let mut packages: Vec<_> = output
                        .lines()
                        .filter_map(|line| line.trim().strip_prefix("package:").map(str::to_owned))
                        .collect();
                    packages.sort();
                    Ok(JobResult::Apps(packages))
                });
            }
            let single = ui.button("Install APK…").clicked();
            let batch = serials.len() > 1
                && ui
                    .button(format!("Install on all {}…", serials.len()))
                    .clicked();
            if single || batch {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Android package", &["apk"])
                    .pick_file()
                {
                    let ids = if batch {
                        serials.to_vec()
                    } else {
                        vec![self.serial.clone()]
                    };
                    self.start(ui, "Installing APK…", move |_| {
                        batch_run(&ids, |id| {
                            run(
                                id,
                                vec!["install".into(), "-r".into(), path.clone().into_os_string()],
                            )
                        })
                    });
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.app_filter)
                    .hint_text("Search packages")
                    .desired_width(180.0),
            );
            ui.label(format!("{} apps", self.packages.len()));
        });
        let mut launch = None;
        let filter = self.app_filter.to_lowercase();
        ScrollArea::vertical()
            .id_salt("tools-apps")
            .max_height(350.0)
            .show(ui, |ui| {
                if self.packages.is_empty() {
                    ui.label("Refresh the list to find user-installed apps.");
                }
                for package in self
                    .packages
                    .iter()
                    .filter(|package| package.to_lowercase().contains(&filter))
                {
                    ui.horizontal(|ui| {
                        if ui.small_button("Launch").clicked() {
                            launch = Some(package.clone());
                        }
                        ui.label(package);
                    });
                }
            });
        if let Some(package) = launch {
            self.start(ui, "Launching app…", move |serial| {
                shell(
                    &serial,
                    &format!(
                        "monkey -p {} -c android.intent.category.LAUNCHER 1",
                        shell_quote(&package)
                    ),
                )
                .map(JobResult::Message)
            });
        }
    }

    fn controls_ui(&mut self, ui: &mut Ui, serials: &[String]) {
        ui.label(RichText::new("Device controls").heading());
        ui.horizontal_wrapped(|ui| {
            for (text, keycode) in [
                ("Home", "3"),
                ("Back", "4"),
                ("Recent apps", "187"),
                ("Wake", "224"),
                ("Power", "26"),
                ("Volume +", "24"),
                ("Volume −", "25"),
                ("Toggle mute", "164"),
                ("Notifications", "83"),
                ("Settings", "176"),
            ] {
                if ui.button(text).clicked() {
                    self.start(ui, "Sending key…", move |serial| {
                        shell(&serial, &format!("input keyevent {keycode}")).map(JobResult::Message)
                    });
                }
            }
        });
        ui.add_space(16.0);
        if serials.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Send to all {} selected:", serials.len()));
                for (label, key) in [("Home", "3"), ("Back", "4"), ("Recent apps", "187")] {
                    if ui.button(label).clicked() {
                        let ids = serials.to_vec();
                        self.start(ui, "Sending group key…", move |_| {
                            batch_run(&ids, |id| shell(id, &format!("input keyevent {key}")))
                        });
                    }
                }
            });
        }
        if ui.button("Save screenshot…").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("PNG image", &["png"])
                .set_file_name("screenshot.png")
                .save_file()
            {
                self.start(ui, "Capturing screenshot…", move |serial| {
                    capture_screenshot(&serial, path)
                });
            }
        }
    }

    fn shell_ui(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("ADB shell").heading());
        ui.add(
            egui::TextEdit::multiline(&mut self.shell_command)
                .font(egui::TextStyle::Monospace)
                .hint_text("Enter an Android shell command")
                .desired_width(f32::INFINITY)
                .desired_rows(4),
        );
        if ui
            .add_enabled(
                !self.shell_command.trim().is_empty(),
                egui::Button::new("Run command"),
            )
            .clicked()
        {
            let command = self.shell_command.clone();
            self.start(ui, "Running shell command…", move |serial| {
                shell(&serial, &command).map(JobResult::Message)
            });
        }
    }

    fn list_files(&mut self, ui: &Ui, path: String) {
        if !path.starts_with('/') {
            self.output = "Enter an absolute Android path, such as /sdcard.".into();
            return;
        }
        self.start(ui, "Loading files…", move |serial| {
            read_directory(&serial, path, String::new())
        });
    }

    fn start(
        &mut self,
        ui: &Ui,
        label: &str,
        task: impl FnOnce(String) -> TaskResult + Send + 'static,
    ) {
        if self.pending.is_some() || self.serial.is_empty() {
            return;
        }
        let serial = self.serial.clone();
        let ctx = ui.ctx().clone();
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        self.running = label.into();
        thread::spawn(move || {
            let _ = sender.send(task(serial));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("The background task stopped unexpectedly.".into())
            }
        };
        self.pending = None;
        self.running.clear();
        match result {
            Ok(JobResult::Message(message)) => self.output = message,
            Ok(JobResult::Files(path, entries, message)) => {
                self.remote_dir = path;
                self.path_input = self.remote_dir.clone();
                self.output = if message.is_empty() {
                    format!("Loaded {} items from {}.", entries.len(), self.remote_dir)
                } else {
                    message
                };
                self.entries = entries;
                self.selected_file = None;
            }
            Ok(JobResult::Apps(packages)) => {
                self.output = format!("Found {} user-installed apps.", packages.len());
                self.packages = packages;
            }
            Err(message) => self.output = message,
        }
        if self.output.len() > 131_072 {
            let boundary = self
                .output
                .char_indices()
                .take_while(|(index, _)| *index < 131_072)
                .last()
                .map_or(0, |(index, _)| index);
            self.output.truncate(boundary);
            self.output.push_str("\n[Output truncated]");
        }
    }
}

fn batch_run(ids: &[String], task: impl Fn(&str) -> Result<String, String> + Sync) -> TaskResult {
    let mut results = Vec::new();
    for chunk in ids.chunks(3) {
        thread::scope(|scope| {
            let workers: Vec<_> = chunk.iter().map(|id| scope.spawn(|| task(id))).collect();
            for (id, worker) in chunk.iter().zip(workers) {
                let message = match worker.join() {
                    Ok(Ok(msg)) => msg,
                    Ok(Err(error)) => format!("Failed: {error}"),
                    Err(_) => "Worker stopped".into(),
                };
                results.push(format!("{id}: {message}"));
            }
        });
    }
    Ok(JobResult::Message(results.join("\n")))
}

fn remote_join(directory: &str, name: &str) -> String {
    format!("{}/{name}", directory.trim_end_matches('/'))
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn shell(serial: &str, command: &str) -> Result<String, String> {
    run(serial, vec!["shell".into(), command.into()])
}

fn run(serial: &str, args: Vec<OsString>) -> Result<String, String> {
    let output = crate::adb::command()
        .args(["-s", serial])
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    let message = output_text(&output);
    if output.status.success() {
        Ok(if message.is_empty() {
            "Done.".into()
        } else {
            message
        })
    } else {
        Err(format!("ADB failed ({}).\n{message}", output.status))
    }
}

fn output_text(output: &Output) -> String {
    let mut message = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        if !message.is_empty() && !message.ends_with('\n') {
            message.push('\n');
        }
        message.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    message
}

fn read_directory(serial: &str, path: String, message: String) -> TaskResult {
    let output = crate::adb::command()
        .args([
            "-s",
            serial,
            "shell",
            &format!("ls -1Ap -- {}", shell_quote(&remote_join(&path, ""))),
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "Could not list {}.\n{}",
            path,
            output_text(&output)
        ));
    }
    let mut entries: Vec<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| RemoteEntry {
            name: line.trim_end_matches('/').to_owned(),
            directory: line.ends_with('/'),
        })
        .collect();
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(JobResult::Files(path, entries, message))
}

fn capture_screenshot(serial: &str, path: PathBuf) -> TaskResult {
    let output = crate::adb::command()
        .args(["-s", serial, "exec-out", "screencap", "-p"])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() || !output.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(format!(
            "Screenshot failed.\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    std::fs::write(&path, output.stdout).map_err(|error| error.to_string())?;
    Ok(JobResult::Message(format!(
        "Screenshot saved to {}",
        path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_keeps_errors_and_continues() {
        let ids = ["one", "two", "three", "four"].map(str::to_string);
        let Ok(JobResult::Message(result)) = batch_run(&ids, |id| {
            if id == "two" {
                Err("offline".into())
            } else {
                Ok("ok".into())
            }
        }) else {
            panic!()
        };
        assert_eq!(result, "one: ok\ntwo: Failed: offline\nthree: ok\nfour: ok");
    }
    #[test]
    fn remote_paths_preserve_spaces_and_quote_shell_metacharacters() {
        assert_eq!(remote_join("/", "file name"), "/file name");
        assert_eq!(
            shell_quote("/sdcard/a'b; $(id)"),
            "'/sdcard/a'\\''b; $(id)'"
        );
    }
}
