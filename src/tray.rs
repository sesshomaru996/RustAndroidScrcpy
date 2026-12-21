use eframe::egui::{Context, Modal, Ui, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::sync::{mpsc, Arc};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{ShowWindowAsync, SW_SHOW, SW_SHOWNOACTIVATE},
};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum OnClose {
    Ask,
    Tray,
    Exit,
}

impl OnClose {
    pub fn ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("When closing the manager");
            ui.radio_value(self, Self::Ask, "Ask each time");
            ui.radio_value(self, Self::Tray, "Minimize to tray");
            ui.radio_value(self, Self::Exit, "Exit");
        });
    }
}

enum Action {
    Restore,
    Exit,
}

pub struct Tray {
    icon: Option<TrayIcon>,
    actions: mpsc::Receiver<Action>,
    asking: bool,
    exiting: bool,
}

impl Tray {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let RawWindowHandle::Win32(window) =
            cc.window_handle().expect("native manager window").as_raw()
        else {
            unreachable!("Windows only");
        };
        let hwnd = window.hwnd;
        let (tx, actions) = mpsc::channel();
        let context = cc.egui_ctx.clone();
        let send = move |action| {
            let show = if matches!(action, Action::Exit) {
                SW_SHOWNOACTIVATE
            } else {
                SW_SHOW
            };
            if tx.send(action).is_ok() {
                // Hidden Win32 windows don't receive the paint needed for egui's next update.
                unsafe {
                    let _ = ShowWindowAsync(HWND(hwnd.get() as _), show);
                }
                context.request_repaint();
            }
        };
        let click = send.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                click(Action::Restore);
            }
        }));
        MenuEvent::set_event_handler(Some(Arc::new(move |event| match event.id.0.as_str() {
            "restore" => send(Action::Restore),
            "exit" => send(Action::Exit),
            _ => (),
        })));
        Self {
            icon: None,
            actions,
            asking: false,
            exiting: false,
        }
    }

    fn icon() -> Result<TrayIcon, Box<dyn std::error::Error>> {
        let menu = Menu::with_items(&[
            &MenuItem::with_id("restore", "Open RustAndroidScrcpy", true, None),
            &MenuItem::with_id("exit", "Exit", true, None),
        ])?;
        let pixels = (0..16 * 16)
            .flat_map(|i| match (i % 16, i / 16) {
                (4..=11, 1..=14) if !matches!((i % 16, i / 16), (5..=10, 3..=11) | (7..=8, 13)) => {
                    [255, 255, 255, 255]
                }
                _ => [0, 111, 99, 255],
            })
            .collect();
        Ok(TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(pixels, 16, 16)?)
            .with_tooltip("RustAndroidScrcpy")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?)
    }

    pub fn hidden(&mut self, ctx: &Context, mode: OnClose, notice: &mut String) -> bool {
        if let Ok(action) = self.actions.try_recv() {
            self.icon = None;
            match action {
                Action::Restore => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                Action::Exit => self.exiting = true,
            }
        }
        if self.exiting {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }
        let mut hide = false;
        if ctx.input(|i| i.viewport().close_requested()) {
            if mode == OnClose::Exit {
                return true;
            }
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.asking = mode == OnClose::Ask;
            hide = !self.asking;
        }
        if self.asking {
            let dialog = Modal::new("close-manager".into()).show(ctx, |ui| {
                ui.heading("Close RustAndroidScrcpy?");
                ui.label("Independent mirror windows will stay open.");
                ui.horizontal(|ui| {
                    hide = super::primary(ui, "Minimize to tray").clicked();
                    if ui.button("Exit").clicked() {
                        self.exiting = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    if ui.button("Cancel").clicked() {
                        self.asking = false;
                    }
                });
            });
            if dialog.should_close() {
                self.asking = false;
            }
        }
        if hide {
            self.asking = false;
            match Self::icon() {
                Ok(icon) => {
                    self.icon = Some(icon);
                    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                }
                Err(err) => {
                    *notice = format!("Could not minimize to tray: {err}");
                    self.asking = true;
                }
            }
        }
        self.icon.is_some()
    }
}

#[test]
fn tray_exit_bypasses_close_prompt() {
    use eframe::egui::{RawInput, ViewportEvent, ViewportId};

    let ctx = Context::default();
    let (tx, actions) = mpsc::channel();
    let mut tray = Tray {
        icon: None,
        actions,
        asking: false,
        exiting: false,
    };
    let mut input = RawInput::default();
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(ViewportEvent::Close);
    let mut close = || {
        let output = ctx.run(input.clone(), |ctx| {
            tray.hidden(ctx, OnClose::Ask, &mut String::new());
        });
        output.viewport_output[&ViewportId::ROOT].commands.clone()
    };
    assert!(close().contains(&ViewportCommand::CancelClose));
    tx.send(Action::Exit).unwrap();
    let commands = close();
    assert!(commands.contains(&ViewportCommand::Close));
    assert!(!commands.contains(&ViewportCommand::CancelClose));
}
