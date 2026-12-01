mod engine;
mod macro_file;
mod updater;

use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use eframe::egui::{self, Color32, RichText};
use engine::{Message, Mode, State};
use macro_file::MacroFile;

const SETTINGS_ICON: &str = "⚙";

enum UpdateMessage {
    Checked(Result<Option<updater::AvailableUpdate>, String>),
    InstallStarted(Result<(), String>),
}

struct ClickCraft {
    logo: egui::TextureHandle,
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    path: Option<PathBuf>,
    speed: f32,
    repeats: u32,
    delay: u32,
    listener_failed: bool,
    close_after_playback: bool,
    settings_open: bool,
    auto_updates: bool,
    update_status: String,
    available_update: Option<updater::AvailableUpdate>,
    update_tx: Sender<UpdateMessage>,
    update_rx: Receiver<UpdateMessage>,
    auto_install_pending: bool,
}

struct HotkeyPause {
    state: Arc<Mutex<State>>,
    was_paused: bool,
}

impl HotkeyPause {
    fn new(state: &Arc<Mutex<State>>) -> Self {
        let mut locked = state.lock().expect("state lock poisoned");
        let was_paused = locked.suspend_hotkeys;
        locked.suspend_hotkeys = true;
        Self {
            state: state.clone(),
            was_paused,
        }
    }
}

impl Drop for HotkeyPause {
    fn drop(&mut self) {
        self.state
            .lock()
            .expect("state lock poisoned")
            .suspend_hotkeys = self.was_paused;
    }
}

impl ClickCraft {
    fn new(cc: &eframe::CreationContext<'_>, icon: &egui::IconData) -> Self {
        let logo = cc.egui_ctx.load_texture(
            "clickcraft-logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::NEAREST,
        );
        let state = Arc::new(Mutex::new(State::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        engine::start_listener(
            state.clone(),
            cancel.clone(),
            tx.clone(),
            cc.egui_ctx.clone(),
        );
        let (auto_updates, update_status) = match updater::load_settings() {
            Ok(settings) => (
                settings.auto_updates,
                if settings.auto_updates {
                    "Automatic updates are enabled.".to_owned()
                } else {
                    "Automatic updates are disabled.".to_owned()
                },
            ),
            Err(error) => (false, error),
        };
        let mut app = Self {
            logo,
            state,
            cancel,
            tx,
            rx,
            path: None,
            speed: 1.0,
            repeats: 1,
            delay: 3,
            listener_failed: false,
            close_after_playback: false,
            settings_open: false,
            auto_updates,
            update_status,
            available_update: None,
            update_tx,
            update_rx,
            auto_install_pending: false,
        };
        if app.auto_updates {
            app.check_for_updates(&cc.egui_ctx);
        }
        app
    }

    fn set_message(&self, message: impl Into<String>) {
        self.state.lock().expect("state lock poisoned").message = message.into();
    }

    fn confirm_discard(&self) -> bool {
        let state = self.state.lock().expect("state lock poisoned");
        if !state.dirty || state.events.is_empty() {
            return true;
        }
        drop(state);
        let _pause = HotkeyPause::new(&self.state);
        rfd::MessageDialog::new()
            .set_title("Unsaved recording")
            .set_description("Discard the unsaved recording?")
            .set_buttons(rfd::MessageButtons::YesNo)
            .set_level(rfd::MessageLevel::Warning)
            .show()
            == rfd::MessageDialogResult::Yes
    }

    fn open(&mut self) {
        let _pause = HotkeyPause::new(&self.state);
        if !self.confirm_discard() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("ClickCraft macro", &["clickcraft", "json"])
            .pick_file()
        else {
            return;
        };
        let result = (|| -> Result<MacroFile, String> {
            let metadata = fs::metadata(&path).map_err(|e| e.to_string())?;
            if metadata.len() > 128 * 1024 * 1024 {
                return Err("File is larger than 128 MB.".into());
            }
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            let file: MacroFile = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            file.validate()?;
            Ok(file)
        })();
        match result {
            Ok(file) => {
                let mut state = self.state.lock().expect("state lock poisoned");
                state.events = file.events;
                state.dirty = false;
                state.message = format!("Loaded {} events.", state.events.len());
                self.path = Some(path);
            }
            Err(error) => self.set_message(format!("Could not open macro: {error}")),
        }
    }

    fn save(&mut self) {
        let _pause = HotkeyPause::new(&self.state);
        let Some(path) = rfd::FileDialog::new()
            .add_filter("ClickCraft macro", &["clickcraft"])
            .set_file_name(
                self.path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("macro.clickcraft"),
            )
            .save_file()
        else {
            return;
        };
        let file = MacroFile::new(
            self.state
                .lock()
                .expect("state lock poisoned")
                .events
                .clone(),
        );
        let result = file
            .validate()
            .and_then(|()| serde_json::to_vec_pretty(&file).map_err(|e| e.to_string()))
            .and_then(|bytes| fs::write(&path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                let mut state = self.state.lock().expect("state lock poisoned");
                state.dirty = false;
                state.message = format!("Saved {} events.", state.events.len());
                self.path = Some(path);
            }
            Err(error) => self.set_message(format!("Could not save macro: {error}")),
        }
    }

    fn play(&mut self, ctx: &egui::Context) {
        let mut state = self.state.lock().expect("state lock poisoned");
        if state.mode != Mode::Idle {
            return;
        }
        if state.events.is_empty() {
            state.message = "Record or open a macro first.".into();
            return;
        }
        let file = MacroFile::new(state.events.clone());
        if let Err(error) = file.validate() {
            state.message = format!("Cannot play macro: {error}");
            return;
        }
        self.cancel.store(false, Ordering::SeqCst);
        state.mode = Mode::Playing;
        state.message = format!("Playing in {} seconds. Press F9 to stop.", self.delay);
        drop(state);
        engine::start_playback(
            file,
            self.speed,
            self.repeats,
            Duration::from_secs(self.delay.into()),
            self.cancel.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
    }

    fn process_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::PlayRequested => self.play(ctx),
                Message::ListenerFailed(error) => {
                    self.listener_failed = true;
                    let mut state = self.state.lock().expect("state lock poisoned");
                    if state.mode == Mode::Recording {
                        state.toggle_recording();
                    }
                    state.message = error;
                }
                Message::PlaybackFinished(result) => {
                    let mut state = self.state.lock().expect("state lock poisoned");
                    state.mode = Mode::Idle;
                    state.message = match result {
                        Ok(true) => "Playback finished.".into(),
                        Ok(false) => "Playback stopped.".into(),
                        Err(error) => format!("Playback failed: {error}"),
                    };
                    if self.close_after_playback {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
    }

    fn check_for_updates(&mut self, ctx: &egui::Context) {
        if self.update_status == "Checking for updates…"
            || self.update_status.starts_with("Downloading update")
        {
            return;
        }
        self.available_update = None;
        self.update_status = "Checking for updates…".into();
        let tx = self.update_tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(UpdateMessage::Checked(updater::check_for_update()));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
    }

    fn install_update(&mut self, update: updater::AvailableUpdate, ctx: &egui::Context) {
        self.available_update = None;
        self.auto_install_pending = false;
        self.update_status = format!("Downloading update v{}…", update.version);
        let tx = self.update_tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(UpdateMessage::InstallStarted(
                updater::download_and_install(&update),
            ));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
    }

    fn process_update_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.update_rx.try_recv() {
            match message {
                UpdateMessage::Checked(Ok(Some(update))) => {
                    self.update_status = format!("Update v{} is available.", update.version);
                    self.available_update = Some(update.clone());
                    self.auto_install_pending = self.auto_updates;
                }
                UpdateMessage::Checked(Ok(None)) => {
                    self.available_update = None;
                    self.auto_install_pending = false;
                    self.update_status =
                        format!("ClickCraft v{} is up to date.", env!("CARGO_PKG_VERSION"));
                }
                UpdateMessage::Checked(Err(error)) => {
                    self.available_update = None;
                    self.auto_install_pending = false;
                    self.update_status = error;
                }
                UpdateMessage::InstallStarted(Ok(())) => {
                    self.update_status =
                        "The installer has started. ClickCraft will close now.".into();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                UpdateMessage::InstallStarted(Err(error)) => {
                    self.update_status = format!("Could not install update: {error}");
                }
            }
        }
        if self.auto_install_pending {
            let state = self.state.lock().expect("state lock poisoned");
            let can_install = state.mode == Mode::Idle && !state.dirty;
            drop(state);
            if can_install {
                if let Some(update) = self.available_update.clone() {
                    self.install_update(update, ctx);
                }
            }
        }
    }

    fn update_settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Updates");
        let previous = self.auto_updates;
        if ui
            .checkbox(
                &mut self.auto_updates,
                "Automatically install updates when idle",
            )
            .changed()
        {
            let settings = updater::Settings {
                auto_updates: self.auto_updates,
            };
            match updater::save_settings(&settings) {
                Ok(()) if self.auto_updates => self.check_for_updates(ctx),
                Ok(()) => {
                    self.auto_install_pending = false;
                    self.update_status = "Automatic updates are disabled.".into();
                }
                Err(error) => {
                    self.auto_updates = previous;
                    self.update_status = error;
                }
            }
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.update_status.starts_with("Checking for updates")
                        && !self.update_status.starts_with("Downloading update"),
                    egui::Button::new("Check now"),
                )
                .clicked()
            {
                self.check_for_updates(ctx);
            }
            if let Some(update) = self.available_update.clone() {
                let state = self.state.lock().expect("state lock poisoned");
                let can_install = state.mode == Mode::Idle && !state.dirty;
                drop(state);
                if ui
                    .add_enabled(
                        can_install,
                        egui::Button::new(format!("Install v{}", update.version)),
                    )
                    .clicked()
                {
                    self.install_update(update, ctx);
                }
            }
        });
        ui.label(&self.update_status);
        ui.small("Automatic updates may close the app and request administrator approval.");
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("settings"),
            egui::ViewportBuilder::default()
                .with_title("ClickCraft Settings")
                .with_inner_size([430.0, 180.0])
                .with_min_inner_size([350.0, 160.0]),
            |child_ctx, class| {
                if class == egui::ViewportClass::Embedded {
                    egui::Window::new("Settings")
                        .open(&mut open)
                        .show(child_ctx, |ui| {
                            self.update_settings_ui(ui, ctx);
                        });
                } else {
                    egui::CentralPanel::default().show(child_ctx, |ui| {
                        self.update_settings_ui(ui, ctx);
                    });
                    if child_ctx.input(|input| input.viewport().close_requested()) {
                        open = false;
                    }
                }
            },
        );
        self.settings_open = open;
    }
}

impl eframe::App for ClickCraft {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_messages(ctx);
        self.process_update_messages(ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            let mode = self.state.lock().expect("state lock poisoned").mode;
            if mode == Mode::Playing {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_after_playback = true;
                self.cancel.store(true, Ordering::SeqCst);
            } else if !self.confirm_discard() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }

        let (mode, count, duration, dirty, message) = {
            let state = self.state.lock().expect("state lock poisoned");
            (
                state.mode,
                state.events.len(),
                state.events.last().map_or(0, |event| event.at_ms),
                state.dirty,
                state.message.clone(),
            )
        };
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.image((self.logo.id(), egui::vec2(56.0, 56.0)));
                ui.vertical(|ui| {
                    ui.heading(RichText::new("ClickCraft").size(30.0).strong());
                    ui.label("Record once. Play it back whenever you need.");
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tooltip = if self.available_update.is_some() {
                        "Settings (update available)"
                    } else {
                        "Settings"
                    };
                    let response = ui
                        .add(
                            egui::Button::new(RichText::new(SETTINGS_ICON).size(22.0))
                                .min_size(egui::vec2(34.0, 34.0)),
                        )
                        .on_hover_text(tooltip);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
                    });
                    if self.available_update.is_some() {
                        ui.painter().circle_filled(
                            response.rect.right_top() + egui::vec2(-4.0, 4.0),
                            3.0,
                            ui.visuals().hyperlink_color,
                        );
                    }
                    if response.clicked() {
                        self.settings_open = true;
                    }
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let status_color = match mode {
                    Mode::Recording => Color32::from_rgb(230, 90, 90),
                    Mode::Playing => Color32::from_rgb(95, 190, 130),
                    Mode::Idle => Color32::from_rgb(130, 160, 210),
                };
                ui.label(
                    RichText::new(format!("{mode:?}"))
                        .color(status_color)
                        .strong(),
                );
                ui.label(format!(
                    "  {count} events  ·  {:.1} seconds{}",
                    duration as f64 / 1000.0,
                    if dirty { "  ·  Unsaved" } else { "" }
                ));
            });
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.listener_failed && mode != Mode::Playing,
                        egui::Button::new(if mode == Mode::Recording {
                            "■ Stop recording"
                        } else {
                            "● Record"
                        })
                        .min_size(egui::vec2(125.0, 38.0)),
                    )
                    .clicked()
                {
                    self.state
                        .lock()
                        .expect("state lock poisoned")
                        .toggle_recording();
                    self.path = None;
                }
                if mode == Mode::Playing {
                    if ui
                        .add(egui::Button::new("■ Stop playback").min_size(egui::vec2(125.0, 38.0)))
                        .clicked()
                    {
                        self.cancel.store(true, Ordering::SeqCst);
                    }
                } else if ui
                    .add_enabled(
                        mode == Mode::Idle && count > 0,
                        egui::Button::new("▶ Play").min_size(egui::vec2(125.0, 38.0)),
                    )
                    .clicked()
                {
                    self.play(ctx);
                }
                if ui
                    .add_enabled(
                        mode == Mode::Idle,
                        egui::Button::new("Open…").min_size(egui::vec2(75.0, 38.0)),
                    )
                    .clicked()
                {
                    self.open();
                }
                if ui
                    .add_enabled(
                        mode == Mode::Idle && count > 0,
                        egui::Button::new("Save…").min_size(egui::vec2(75.0, 38.0)),
                    )
                    .clicked()
                {
                    self.save();
                }
                if ui
                    .add_enabled(
                        mode == Mode::Idle && count > 0,
                        egui::Button::new("Clear").min_size(egui::vec2(60.0, 38.0)),
                    )
                    .clicked()
                {
                    let _pause = HotkeyPause::new(&self.state);
                    if self.confirm_discard() {
                        let mut state = self.state.lock().expect("state lock poisoned");
                        state.events.clear();
                        state.dirty = false;
                        state.message = "Recording cleared.".into();
                        self.path = None;
                    }
                }
            });
            ui.add_space(12.0);
            ui.add_enabled_ui(mode == Mode::Idle, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Speed");
                    ui.add(egui::Slider::new(&mut self.speed, 0.25..=4.0).suffix("×"));
                    ui.label("Repeats");
                    ui.add(egui::DragValue::new(&mut self.repeats).range(1..=10_000));
                    ui.label("Start delay");
                    ui.add(
                        egui::DragValue::new(&mut self.delay)
                            .range(0..=60)
                            .suffix(" s"),
                    );
                });
            });
            ui.add_space(10.0);
            ui.separator();
            ui.label(RichText::new(message).strong());
            ui.add_space(8.0);
            ui.label("F8  Start / stop recording     F9  Play / stop playback");
            ui.small("Use F8 to stop recording without capturing clicks on ClickCraft.");
            if self.listener_failed {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    "Global input is unavailable. Restart after correcting the issue.",
                );
                #[cfg(target_os = "macos")]
                if ui.button("Open Accessibility Settings").clicked() {
                    if let Err(error) = std::process::Command::new("open")
                        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
                        .spawn()
                    {
                        self.set_message(format!("Could not open Accessibility settings: {error}"));
                    }
                }
            }
        });
        self.show_settings(ctx);
    }
}

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../ClickCraft_logo.png"))
        .expect("ClickCraft logo must be a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([700.0, 390.0])
            .with_min_inner_size([620.0, 360.0])
            .with_icon(icon.clone()),
        ..Default::default()
    };
    eframe::run_native(
        "ClickCraft",
        options,
        Box::new(move |cc| Ok(Box::new(ClickCraft::new(cc, &icon)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_icon_is_available_in_default_font() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            assert!(ctx.fonts(|fonts| fonts.has_glyph(
                &egui::FontId::proportional(22.0),
                SETTINGS_ICON.chars().next().unwrap()
            )));
        });
    }

    #[test]
    fn settings_window_only_shows_update_controls_when_open() {
        let ctx = egui::Context::default();
        let logo = ctx.load_texture(
            "test-logo",
            egui::ColorImage::new([1, 1], Color32::WHITE),
            egui::TextureOptions::default(),
        );
        let (tx, rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        let mut app = ClickCraft {
            logo,
            state: Arc::new(Mutex::new(State::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
            path: None,
            speed: 1.0,
            repeats: 1,
            delay: 3,
            listener_failed: false,
            close_after_playback: false,
            settings_open: false,
            auto_updates: false,
            update_status: "Automatic updates are disabled.".into(),
            available_update: None,
            update_tx,
            update_rx,
            auto_install_pending: false,
        };
        let render = |app: &mut ClickCraft| {
            ctx.run(egui::RawInput::default(), |ctx| app.show_settings(ctx))
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(render(&mut app).is_empty());
        app.settings_open = true;
        let _ = render(&mut app);
        let text = render(&mut app);
        assert!(text.iter().any(|label| label == "Check now"));
        assert!(text
            .iter()
            .any(|label| label == "Automatically install updates when idle"));
        app.settings_open = false;
        assert!(render(&mut app).is_empty());
    }
}
