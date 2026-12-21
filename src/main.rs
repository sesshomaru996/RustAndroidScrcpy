#![windows_subsystem = "windows"]
mod actions;
mod adb;
mod adb_wire;
mod dashboard;
mod pairing;
mod pairing_ui;
mod preview;
mod state;
mod tray;

use eframe::egui::*;
use serde::{Deserialize, Serialize};
use state::tool;
use std::{
    collections::{HashMap, HashSet},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

const TEAL: Color32 = Color32::from_rgb(0, 111, 99);
const INK: Color32 = Color32::from_rgb(22, 39, 54);
const MUTED: Color32 = Color32::from_rgb(82, 102, 119);
const BG: Color32 = Color32::from_rgb(241, 245, 248);
const PROFILES: [(&str, u32, u32, u32); 3] = [
    ("Focus", 1920, 60, 8),
    ("Balanced", 1280, 30, 4),
    ("Economy", 640, 15, 1),
];

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    profile: usize,
    audio: bool,
    screen_off: bool,
    show_touches: bool,
    gpu: bool,
    top: bool,
    codec: String,
    aliases: HashMap<String, String>,
    groups: HashMap<String, String>,
    on_close: tray::OnClose,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            profile: 1,
            audio: false,
            screen_off: false,
            show_touches: false,
            gpu: false,
            top: false,
            codec: "h264".into(),
            aliases: HashMap::new(),
            groups: HashMap::new(),
            on_close: tray::OnClose::Ask,
        }
    }
}
impl Settings {
    fn load(root: &std::path::Path) -> Self {
        let file = root.join("settings.json");
        let bytes = match std::fs::read(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::read(root.with_file_name("EscrcpyNative").join("settings.json"))
            }
            result => result,
        };
        bytes
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default()
    }
    fn args(&self, id: &str) -> Vec<String> {
        let (_, size, fps, rate) = PROFILES[self.profile];
        let mut a = vec![
            "--serial".into(),
            id.into(),
            format!("--max-size={size}"),
            format!("--max-fps={fps}"),
            format!("--video-bit-rate={rate}M"),
            format!("--video-codec={}", self.codec),
        ];
        if self.screen_off {
            a.extend(["--turn-screen-off".into(), "--keep-active".into()]);
        } else {
            a.push("--no-power-on".into());
        }
        if self.show_touches {
            a.push("--show-touches".into());
        }
        if !self.audio {
            a.push("--no-audio".into())
        }
        if self.top {
            a.push("--always-on-top".into())
        }
        a
    }
    fn save(&self) -> std::io::Result<()> {
        let p = state::root().join("settings.json");
        std::fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, p)
    }
}
struct Stream {
    session: preview::Preview,
    texture: Option<TextureHandle>,
}
struct App {
    devices: Vec<adb::Device>,
    rx: mpsc::Receiver<Result<Vec<adb::Device>, String>>,
    selected: HashSet<String>,
    mirrors: HashMap<String, Child>,
    streams: HashMap<String, Stream>,
    settings: Settings,
    actions: actions::Actions,
    dashboard: dashboard::Dashboard,
    tray: tray::Tray,
    tab: usize,
    query: String,
    address: String,
    notice: String,
    connection: Option<mpsc::Receiver<String>>,
    pairing: pairing_ui::Pairing,
    grid: bool,
}
fn primary(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(TEAL)
            .corner_radius(7),
    )
}
fn card() -> Frame {
    Frame::new()
        .fill(Color32::WHITE)
        .corner_radius(12)
        .inner_margin(16)
        .stroke(Stroke::new(1_f32, Color32::from_gray(224)))
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        let mut style = (*ctx.style()).clone();
        style.visuals = Visuals::light();
        style.visuals.override_text_color = Some(INK);
        style.visuals.panel_fill = BG;
        style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(229, 237, 241);
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(12.));
        style.spacing.button_padding = vec2(13., 8.);
        style.spacing.item_spacing = vec2(10., 10.);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.));
        ctx.set_style(style);
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        adb::watch(tx, c);
        let mut settings = Settings::load(&state::root());
        if settings.profile >= PROFILES.len() {
            settings.profile = 1
        }
        Self {
            settings,
            rx,
            devices: vec![],
            selected: HashSet::new(),
            mirrors: HashMap::new(),
            streams: HashMap::new(),
            actions: Default::default(),
            dashboard: Default::default(),
            tray: tray::Tray::new(cc),
            tab: 0,
            query: String::new(),
            address: String::new(),
            notice: "Waiting for ADB…".into(),
            connection: None,
            pairing: Default::default(),
            grid: false,
        }
    }
    fn sync(&mut self, ctx: &Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Ok(ds) => {
                    let first = self.devices.is_empty();
                    self.devices = ds;
                    self.devices.sort_by_key(|d| d.state != "device");
                    self.selected.retain(|id| {
                        self.devices
                            .iter()
                            .any(|d| &d.serial == id && d.state == "device")
                    });
                    if first && self.devices.iter().filter(|d| d.state == "device").count() == 1 {
                        self.selected.insert(self.devices[0].serial.clone());
                    }
                    self.notice = "ADB connected   /   Listening for device changes".into();
                }
                Err(e) => {
                    self.devices.clear();
                    self.selected.clear();
                    self.notice = e;
                }
            }
        }
        if let Some(Ok(msg)) = self.connection.as_ref().map(|r| r.try_recv()) {
            self.notice = msg;
            self.connection = None;
        }
        self.mirrors.retain(|id, p| match p.try_wait() {
            Ok(None) => true,
            Ok(Some(s)) => {
                if !s.success() {
                    self.notice = format!(
                        "Mirror exited ({s}) on {id}. Check %LOCALAPPDATA%/RustAndroidScrcpy."
                    );
                }
                false
            }
            Err(e) => {
                self.notice = e.to_string();
                false
            }
        });
        if !self.mirrors.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        self.streams.retain(|id, _| {
            self.grid
                && self.tab == 0
                && self.selected.contains(id)
                && !self.mirrors.contains_key(id)
                && ctx.input(|i| i.viewport().minimized != Some(true))
        });
    }
    fn mirror(&mut self, id: &str, record: bool) {
        if self.mirrors.contains_key(id) {
            return;
        }
        let mut cmd = Command::new(tool("scrcpy"));
        cmd.args(self.settings.args(id))
            .env("ADB", tool("adb"))
            .creation_flags(0x08000000);
        if record {
            let Some(path) = rfd::FileDialog::new()
                .set_file_name("capture.mp4")
                .add_filter("MP4", &["mp4"])
                .save_file()
            else {
                return;
            };
            cmd.arg("--record").arg(path);
        }
        let folder = state::root();
        if std::fs::create_dir_all(&folder).is_ok() {
            if let Ok(file) = std::fs::File::create(folder.join(format!(
                "mirror-{}.log",
                id.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            ))) {
                cmd.stderr(Stdio::from(file));
            }
        }
        self.streams.remove(id);
        match cmd.spawn() {
            Ok(child) => {
                self.mirrors.insert(id.into(), child);
                self.notice =
                    "Close the mirror window to end the session or finalize recording.".into();
            }
            Err(e) => self.notice = e.to_string(),
        }
    }
    fn connect(&mut self, ctx: Context) {
        let addr = self.address.trim().to_owned();
        if addr.parse::<std::net::SocketAddr>().is_err()
            && addr.parse::<std::net::Ipv4Addr>().is_err()
        {
            self.notice = "Enter an IP address with the wireless debugging port.".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.connection = Some(rx);
        self.notice = "Connecting…".into();
        std::thread::spawn(move || {
            let result = adb::command()
                .args(["connect", &addr])
                .output()
                .map(|o| {
                    format!(
                        "{}{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    )
                })
                .unwrap_or_else(|e| e.to_string());
            let _ = tx.send(result.trim().into());
            ctx.request_repaint();
        });
    }
    fn devices_ui(&mut self, ui: &mut Ui) {
        let mut select_visible = false;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text("Model, IP, group or serial")
                    .desired_width(190.),
            );
            if ui.button("Select visible").clicked() {
                select_visible = true;
            }
            if ui.button("Clear").clicked() {
                self.selected.clear()
            }
            ui.toggle_value(&mut self.grid, "Live grid")
                .on_hover_text("Preview selected devices. Hidden tiles stop streaming.");
            ui.add_enabled_ui(!self.selected.is_empty(), |ui| {
                if primary(ui, "Mirror selected").clicked() {
                    for id in self.selected.clone() {
                        self.mirror(&id, false);
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("New sessions:");
            ui.checkbox(&mut self.settings.screen_off, "Screen off while mirroring")
                .on_hover_text("Keep Android awake and controllable with the physical display off. Applies to Mirror and Record.");
            ui.checkbox(&mut self.settings.show_touches, "Show physical touches")
                .on_hover_text("Highlight touches on the phone, not mouse clicks.");
        });
        ui.add_space(6.);
        let q = self.query.to_lowercase();
        let devices: Vec<_> = self
            .devices
            .iter()
            .filter(|d| {
                format!(
                    "{} {} {} {} {}",
                    self.settings
                        .groups
                        .get(&d.serial)
                        .map(String::as_str)
                        .unwrap_or(""),
                    d.model,
                    d.ip,
                    d.serial,
                    self.settings
                        .aliases
                        .get(&d.serial)
                        .map(String::as_str)
                        .unwrap_or("")
                )
                .to_lowercase()
                .contains(&q)
            })
            .cloned()
            .collect();
        if select_visible {
            self.selected = devices
                .iter()
                .filter(|d| d.state == "device")
                .map(|d| d.serial.clone())
                .collect();
        }
        let mut visible = HashSet::new();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if devices.is_empty() {
                    ui.label("No matching devices. Connect via USB or use Wireless ADB below.");
                }
                let cols = if self.grid {
                    ((ui.available_width() + 10.) / 270.).floor().max(1.) as usize
                } else {
                    1
                };
                let width = (ui.available_width() + 10.) / cols as f32 - 10.;
                for row in devices.chunks(cols) {
                    ui.horizontal_top(|ui| {
                        for d in row {
                            let id = &d.serial;
                            ui.push_id(id, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(width);
                                    card().show(ui, |ui| {
                                        ui.set_width(width - 34.);
                                        let mut checked = self.selected.contains(id);
                                        let online = d.state == "device";
                                        ui.horizontal_wrapped(|ui| {
                                            if ui
                                                .add_enabled(
                                                    online,
                                                    Checkbox::without_text(&mut checked),
                                                )
                                                .changed()
                                            {
                                                if checked {
                                                    self.selected.insert(id.clone());
                                                } else {
                                                    self.selected.remove(id);
                                                }
                                            }
                                            let name = self
                                                .settings
                                                .aliases
                                                .get(id)
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or(&d.model);
                                            ui.label(
                                                RichText::new(if name.is_empty() {
                                                    id
                                                } else {
                                                    name
                                                })
                                                .size(18.)
                                                .strong(),
                                            );
                                            ui.colored_label(
                                                if online { TEAL } else { MUTED },
                                                if self.mirrors.contains_key(id) {
                                                    "Mirroring"
                                                } else if online {
                                                    "Online"
                                                } else {
                                                    &d.state
                                                },
                                            );
                                        });
                                        if online {
                                            ui.colored_label(
                                                MUTED,
                                                format!(
                                                    "Android {}   /   {}   /   {}",
                                                    d.android, d.ip, d.battery
                                                ),
                                            );
                                        }
                                        if let Some(group) =
                                            self.settings.groups.get(id).filter(|g| !g.is_empty())
                                        {
                                            ui.small(group);
                                        }
                                        if !d.model.is_empty() {
                                            ui.label(RichText::new(id).size(12.).color(MUTED));
                                        }
                                        if self.grid && checked && !self.mirrors.contains_key(id) {
                                            let (r, _) = ui.allocate_exact_size(
                                                vec2(ui.available_width(), 320.),
                                                Sense::hover(),
                                            );
                                            if ui.is_rect_visible(r)
                                                && ui
                                                    .ctx()
                                                    .input(|i| i.viewport().minimized != Some(true))
                                            {
                                                visible.insert(id.clone());
                                                let s = self
                                                    .streams
                                                    .entry(id.clone())
                                                    .or_insert_with(|| Stream {
                                                        session: preview::Preview::start(
                                                            id.clone(),
                                                            ui.ctx().clone(),
                                                            self.settings.gpu,
                                                        ),
                                                        texture: None,
                                                    });
                                                if let Some(frame) = s.session.frame() {
                                                    if let Some(t) = &mut s.texture {
                                                        t.set(frame, TextureOptions::LINEAR)
                                                    } else {
                                                        s.texture = Some(ui.ctx().load_texture(
                                                            id,
                                                            frame,
                                                            TextureOptions::LINEAR,
                                                        ));
                                                    }
                                                }
                                                ui.painter().rect_filled(r, 8., INK);
                                                if let Some(t) = &s.texture {
                                                    ui.painter().image(
                                                        t.id(),
                                                        Rect::from_center_size(
                                                            r.center(),
                                                            vec2(180., 320.),
                                                        ),
                                                        Rect::from_min_max(
                                                            Pos2::ZERO,
                                                            pos2(1., 1.),
                                                        ),
                                                        Color32::WHITE,
                                                    );
                                                }
                                                ui.small(s.session.status());
                                            } else {
                                                ui.small("Paused");
                                            }
                                        }
                                        ui.add_enabled_ui(online, |ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.add_enabled_ui(
                                                    !self.mirrors.contains_key(id),
                                                    |ui| {
                                                        ui.horizontal(|ui| {
                                                            if primary(ui, "Mirror").clicked() {
                                                                self.mirror(id, false)
                                                            }
                                                            if ui.button("Record MP4").clicked() {
                                                                self.mirror(id, true)
                                                            }
                                                        });
                                                    },
                                                );
                                                if ui.button("Tools").clicked() {
                                                    self.selected = HashSet::from([id.clone()]);
                                                    self.tab = 1;
                                                }
                                            });
                                            if self.mirrors.contains_key(id) {
                                                ui.label("In mirror: Left Alt+O screen off  /  Left Alt+Shift+O screen on  /  Left Alt+R rotate");
                                            }
                                        });
                                    });
                                });
                            });
                        }
                    });
                }
            });
        self.streams.retain(|id, _| visible.contains(id));
    }
    fn settings_ui(&mut self, ui: &mut Ui) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width() - 2.);
            ui.heading("Mirror profile");
            ui.label("Applies to new windows. Size is the longest edge in pixels.");
            for (i, (name, size, fps, rate)) in PROFILES.iter().enumerate() {
                ui.radio_value(
                    &mut self.settings.profile,
                    i,
                    format!("{name}     {size} px   /   {fps} fps   /   {rate} Mbps"),
                );
            }
            ui.horizontal(|ui| {
                ui.label("Codec");
                for codec in ["h264", "h265", "av1"] {
                    ui.selectable_value(&mut self.settings.codec, codec.into(), codec);
                }
            });
            ui.checkbox(&mut self.settings.audio, "Stream audio");
            ui.checkbox(&mut self.settings.top, "Always on top");
            ui.checkbox(
                &mut self.settings.gpu,
                "Try D3D11VA for grid previews (CPU fallback)",
            );
            ui.separator();
            self.settings.on_close.ui(ui);
            ui.separator();
            ui.heading("Names and groups");
            ui.label("Filter by a group on Devices, then choose Select visible.");
            for d in &self.devices {
                ui.horizontal_wrapped(|ui| {
                    ui.label(if d.model.is_empty() {
                        &d.serial
                    } else {
                        &d.model
                    });
                    ui.add(
                        TextEdit::singleline(
                            self.settings.aliases.entry(d.serial.clone()).or_default(),
                        )
                        .hint_text("Local alias")
                        .desired_width(160.),
                    );
                    ui.add(
                        TextEdit::singleline(
                            self.settings.groups.entry(d.serial.clone()).or_default(),
                        )
                        .hint_text("Group")
                        .desired_width(140.),
                    );
                });
            }
            if primary(ui, "Save preferences").clicked() {
                self.notice = self
                    .settings
                    .save()
                    .map(|_| "Preferences saved".into())
                    .unwrap_or_else(|e| e.to_string());
            }
        });
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.sync(ctx);
        if self.pairing.open && ctx.input(|i| i.viewport().close_requested()) {
            self.pairing.close();
        }
        if self
            .tray
            .hidden(ctx, self.settings.on_close, &mut self.notice)
        {
            self.streams.clear();
            return;
        }
        SidePanel::left("nav")
            .resizable(false)
            .exact_width(184.)
            .frame(Frame::new().fill(INK).inner_margin(16))
            .show(ctx, |ui| {
                ui.add_space(14.);
                ui.label(
                    RichText::new("RustAndroidScrcpy")
                        .size(16.)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.colored_label(Color32::from_rgb(117, 220, 197), "NATIVE   /   0.1");
                ui.add_space(28.);
                for (i, title) in ["Devices", "Tools", "AI Automation", "Preferences"]
                    .iter()
                    .enumerate()
                {
                    let fill = if self.tab == i { TEAL } else { INK };
                    if ui
                        .add_sized(
                            [ui.available_width(), 40.],
                            Button::new(RichText::new(*title).color(Color32::WHITE).strong())
                                .fill(fill),
                        )
                        .clicked()
                    {
                        self.tab = i;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.colored_label(
                        Color32::LIGHT_GRAY,
                        format!("{} mirroring", self.mirrors.len()),
                    );
                    ui.colored_label(Color32::WHITE, format!("{} selected", self.selected.len()));
                });
            });
        TopBottomPanel::bottom("status")
            .frame(Frame::new().fill(Color32::WHITE).inner_margin(12))
            .show(ctx, |ui| {
                if self.tab == 0 {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Wireless ADB");
                        ui.add(
                            TextEdit::singleline(&mut self.address)
                                .hint_text("IP:port")
                                .desired_width(185.),
                        );
                        if ui
                            .add_enabled(self.connection.is_none(), Button::new("Connect"))
                            .clicked()
                        {
                            self.connect(ctx.clone())
                        }
                        if primary(ui, "Pair device").clicked() {
                            self.pairing.open = true;
                        }
                        ui.small("Connect uses the port shown after pairing.");
                    });
                }
                ui.colored_label(MUTED, &self.notice);
            });
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(24))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(
                            ["Devices", "Device tools", "AI Automation", "Preferences"][self.tab],
                        )
                        .size(28.)
                        .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.colored_label(
                            TEAL,
                            format!(
                                "{}   /   {} online",
                                PROFILES[self.settings.profile].0,
                                self.devices.iter().filter(|d| d.state == "device").count()
                            ),
                        );
                    });
                });
                ui.add_space(8.);
                match self.tab {
                    0 => self.devices_ui(ui),
                    1 => {
                        let mut ids = self.selected.iter().cloned().collect::<Vec<_>>();
                        ids.sort();
                        ScrollArea::vertical()
                            .id_salt("tools-scroll")
                            .show(ui, |ui| self.actions.ui(ui, &ids));
                    }
                    2 => self.dashboard.ui(ui, &self.devices),
                    _ => {
                        ScrollArea::vertical().show(ui, |ui| self.settings_ui(ui));
                    }
                }
            });
        self.pairing.show(ctx);
    }
}
fn main() -> eframe::Result {
    let result = eframe::run_native(
        "RustAndroidScrcpy",
        eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_inner_size([1080., 720.])
                .with_min_inner_size([780., 550.]),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    );
    preview::shutdown();
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_settings_only_when_new_file_is_absent() -> std::io::Result<()> {
        use std::fs;
        let root = std::env::temp_dir().join(format!("ras-settings-{}", std::process::id()));
        fs::create_dir(&root)?;
        let old = root.join("EscrcpyNative");
        let new = root.join("RustAndroidScrcpy");
        fs::create_dir(&old)?;
        fs::write(old.join("settings.json"), r#"{"profile":2}"#)?;
        assert_eq!(Settings::load(&new).profile, 2);
        fs::create_dir(&new)?;
        fs::write(new.join("settings.json"), r#"{"profile":0}"#)?;
        assert_eq!(Settings::load(&new).profile, 0);
        fs::remove_dir_all(root)
    }

    #[test]
    fn screen_off_keeps_control_and_prevents_idle_sleep() {
        let mut settings = Settings::default();
        let normal = settings.args("phone");
        assert!(normal.iter().any(|a| a == "--no-power-on"));
        settings.screen_off = true;
        settings.show_touches = true;
        let dark = settings.args("phone");
        for flag in ["--turn-screen-off", "--keep-active", "--show-touches"] {
            assert!(!normal.iter().any(|a| a == flag));
            assert!(dark.iter().any(|a| a == flag));
        }
        assert!(!dark
            .iter()
            .any(|a| a == "--no-power-on" || a == "--no-control"));
    }

    #[test]
    fn profile_flags() {
        let mut s = Settings::default();
        for (i, (_, size, fps, rate)) in PROFILES.iter().enumerate() {
            s.profile = i;
            let args = s.args("device-1");
            assert_eq!(args[1], "device-1");
            for flag in [
                format!("--max-size={size}"),
                format!("--max-fps={fps}"),
                format!("--video-bit-rate={rate}M"),
                "--no-audio".into(),
            ] {
                assert!(args.contains(&flag));
            }
        }
    }
}
