use crate::{card, pairing, primary, MUTED, TEAL};
use eframe::egui::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

type Outcome = Result<String, String>;

#[derive(Default)]
pub struct Pairing {
    pub open: bool,
    address: String,
    code: String,
    qr: bool,
    texture: Option<TextureHandle>,
    pending: Option<mpsc::Receiver<Outcome>>,
    cancel: Arc<AtomicBool>,
    result: Option<Outcome>,
}

impl Pairing {
    pub fn close(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        *self = Self::default();
    }

    fn start(&mut self, ctx: Context, task: impl FnOnce(&AtomicBool) -> Outcome + Send + 'static) {
        self.result = None;
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let cancel = self.cancel.clone();
        std::thread::spawn(move || {
            let _ = tx.send(task(&cancel));
            ctx.request_repaint();
        });
    }

    fn new_qr(&mut self, ctx: &Context) {
        match pairing::Qr::new() {
            Ok(qr) => {
                self.texture = Some(ctx.load_texture(
                    "Wireless debugging",
                    qr.image.clone(),
                    TextureOptions::NEAREST,
                ));
                self.start(ctx.clone(), move |cancel| qr.wait(cancel));
            }
            Err(error) => self.result = Some(Err(error)),
        }
    }

    fn manual(&mut self, ui: &mut Ui) {
        ui.visuals_mut().extreme_bg_color = crate::BG;
        ui.label("Choose “Pair device with pairing code” on your phone. Use the port in that dialog, not the connection port.");
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.strong("Pairing IP:port");
                    ui.add(
                        TextEdit::singleline(&mut self.address)
                            .hint_text("IP:port")
                            .desired_width(210.),
                    );
                });
                ui.vertical(|ui| {
                    ui.strong("Pairing code");
                    ui.add(
                        TextEdit::singleline(&mut self.code)
                            .hint_text("6 digits")
                            .password(true)
                            .desired_width(110.),
                    );
                });
            });
            if primary(ui, "Pair and connect").clicked() {
                let address = self.address.clone();
                let code = std::mem::take(&mut self.code);
                self.start(ui.ctx().clone(), move |_| pairing::pair(&address, &code));
            }
        });
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        if let Some(rx) = &self.pending {
            self.result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Pairing stopped unexpectedly.".into()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if self.result.is_some() {
                self.pending = None;
                self.texture = None;
            }
        }
        let modal = Modal::new(Id::new("pair-device")).frame(card()).show(ctx, |ui| {
            ui.set_width(410.);
            ui.horizontal(|ui| {
                ui.heading("Pair a device");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        self.open = false;
                    }
                });
            });
            ui.colored_label(MUTED, "On the same Wi-Fi network, open Developer options > Wireless debugging on Android 11 or newer.");
            ui.horizontal(|ui| {
                let mut qr = self.qr;
                ui.selectable_value(&mut qr, false, "Pairing code");
                ui.selectable_value(&mut qr, true, "QR code");
                if qr != self.qr {
                    self.close();
                    self.open = true;
                    self.qr = qr;
                    if qr {
                        self.new_qr(ctx);
                    }
                }
            });
            if self.qr {
                ui.label("Choose “Pair device with QR code” and scan below.");
                if let Some(texture) = &self.texture {
                    ui.vertical_centered(|ui| {
                        ui.image(texture);
                    });
                } else if ui.button("Generate new QR code").clicked() {
                    self.new_qr(ctx);
                }
            } else {
                self.manual(ui);
            }
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if self.qr { "Waiting for device…" } else { "Pairing…" });
                });
            }
            if let Some(result) = &self.result {
                match result {
                    Ok(msg) => ui.colored_label(TEAL, msg),
                    Err(msg) => ui.colored_label(Color32::from_rgb(174, 45, 35), msg),
                };
            }
        });
        if !self.open || modal.should_close() {
            self.close();
        }
    }
}

#[test]
fn escape_clears_pairing_code_and_signals_cancellation() {
    let ctx = Context::default();
    let mut dialog = Pairing {
        open: true,
        code: "012345".into(),
        ..Default::default()
    };
    let cancel = dialog.cancel.clone();
    let _ = ctx.run(RawInput::default(), |ctx| dialog.show(ctx));
    assert!(dialog.open);
    let mut input = RawInput::default();
    input.events.push(Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    let _ = ctx.run(input, |ctx| dialog.show(ctx));
    assert!(!dialog.open && dialog.code.is_empty());
    assert!(cancel.load(Ordering::Relaxed));
}
