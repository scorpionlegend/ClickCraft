mod builder;
mod engine;
mod hotkey;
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

use builder::Action;
use eframe::egui::{self, Color32, RichText};
use engine::{BuilderCapture, BuilderCaptured, Message, Mode, State};
use hotkey::{Hotkey, HotkeyTarget, Hotkeys};
use macro_file::MacroFile;

const SETTINGS_ICON: &str = "⚙";

fn repeat_label(repeats: Option<u32>) -> String {
    match repeats {
        Some(1) => "1× (no loop)".into(),
        Some(count) => format!("{count}×"),
        None => "Continuous".into(),
    }
}

#[derive(Clone, Copy)]
enum ToolbarIcon {
    Record,
    Play,
    Stop,
    Open,
    Save,
    Clear,
}

fn toolbar_button(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    description: &str,
    icon: ToolbarIcon,
) -> bool {
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new(format!("\n{label}")).min_size(egui::vec2(80.0, 60.0)),
        )
        .on_hover_text(description);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, description));
    let center = response.rect.center_top() + egui::vec2(0.0, 19.0);
    let color = if !enabled {
        ui.visuals().weak_text_color()
    } else {
        match icon {
            ToolbarIcon::Record | ToolbarIcon::Stop | ToolbarIcon::Clear => {
                Color32::from_rgb(220, 65, 65)
            }
            ToolbarIcon::Play => Color32::from_rgb(50, 165, 90),
            ToolbarIcon::Open | ToolbarIcon::Save => Color32::from_rgb(75, 135, 205),
        }
    };
    let painter = ui.painter();
    let point = |x, y| center + egui::vec2(x, y);
    let stroke = egui::Stroke::new(2.0_f32, color);
    match icon {
        ToolbarIcon::Record => {
            painter.circle_filled(center, 9.0, color);
        }
        ToolbarIcon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![point(-7.0, -10.0), point(10.0, 0.0), point(-7.0, 10.0)],
                color,
                egui::Stroke::NONE,
            ));
        }
        ToolbarIcon::Stop => {
            painter.rect_filled(
                egui::Rect::from_center_size(center, egui::vec2(17.0, 17.0)),
                2.0,
                color,
            );
        }
        ToolbarIcon::Open => {
            painter.line_segment([point(-10.0, -6.0), point(-10.0, 9.0)], stroke);
            painter.line_segment([point(-10.0, 9.0), point(10.0, 9.0)], stroke);
            painter.line_segment([point(10.0, 9.0), point(10.0, -4.0)], stroke);
            painter.line_segment([point(-10.0, -6.0), point(-3.0, -6.0)], stroke);
            painter.line_segment([point(-3.0, -6.0), point(-1.0, -3.0)], stroke);
            painter.line_segment([point(-1.0, -3.0), point(10.0, -3.0)], stroke);
        }
        ToolbarIcon::Save => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, egui::vec2(20.0, 20.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                egui::Rect::from_center_size(point(0.0, -5.0), egui::vec2(10.0, 6.0)),
                0.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                egui::Rect::from_center_size(point(0.0, 6.0), egui::vec2(13.0, 6.0)),
                0.0,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        ToolbarIcon::Clear => {
            painter.line_segment(
                [point(-8.0, -8.0), point(8.0, 8.0)],
                egui::Stroke::new(3.0_f32, color),
            );
            painter.line_segment(
                [point(8.0, -8.0), point(-8.0, 8.0)],
                egui::Stroke::new(3.0_f32, color),
            );
        }
    }
    response.clicked()
}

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
    repeats: Option<u32>,
    custom_repeats: u32,
    repeat_custom_open: bool,
    delay: u32,
    listener_failed: bool,
    close_after_playback: bool,
    settings_open: bool,
    auto_updates: bool,
    hotkeys: Hotkeys,
    hotkey_status: String,
    update_status: String,
    available_update: Option<updater::AvailableUpdate>,
    update_tx: Sender<UpdateMessage>,
    update_rx: Receiver<UpdateMessage>,
    auto_install_pending: bool,
    builder_mode: bool,
    builder_actions: Vec<Action>,
    builder_dirty: bool,
    builder_document: bool,
    recording_generation: u64,
    builder_duration: u64,
    builder_drag: Option<usize>,
    mode_status: String,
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
        let (auto_updates, hotkeys, builder_mode, update_status) = match updater::load_settings() {
            Ok(settings) => (
                settings.auto_updates,
                settings.hotkeys,
                settings.builder_mode,
                if settings.auto_updates {
                    "Automatic updates are enabled.".to_owned()
                } else {
                    "Automatic updates are disabled.".to_owned()
                },
            ),
            Err(error) => (false, Hotkeys::default(), false, error),
        };
        let mut initial_state = State::default();
        initial_state.hotkeys = hotkeys;
        initial_state.builder_mode = builder_mode;
        initial_state.message = if builder_mode {
            "Macro builder ready.".into()
        } else {
            format!("Ready. Press {} to record.", hotkeys.record)
        };
        let state = Arc::new(Mutex::new(initial_state));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        engine::start_listener(
            state.clone(),
            cancel.clone(),
            tx.clone(),
            cc.egui_ctx.clone(),
        );
        let mut app = Self {
            logo,
            state,
            cancel,
            tx,
            rx,
            path: None,
            speed: 1.0,
            repeats: Some(1),
            custom_repeats: 1,
            repeat_custom_open: false,
            delay: 3,
            listener_failed: false,
            close_after_playback: false,
            settings_open: false,
            auto_updates,
            hotkeys,
            hotkey_status: String::new(),
            update_status,
            available_update: None,
            update_tx,
            update_rx,
            auto_install_pending: false,
            builder_mode,
            builder_actions: Vec::new(),
            builder_dirty: false,
            builder_document: builder_mode,
            recording_generation: 0,
            builder_duration: 0,
            builder_drag: None,
            mode_status: String::new(),
        };
        if app.auto_updates {
            app.check_for_updates(&cc.egui_ctx);
        }
        app
    }

    fn set_message(&self, message: impl Into<String>) {
        self.state.lock().expect("state lock poisoned").message = message.into();
    }

    // Only prompts while the recording is unsaved; returns false if the action should be abandoned.
    fn confirm_discard(&mut self) -> bool {
        let state = self.state.lock().expect("state lock poisoned");
        if !state.dirty || (state.events.is_empty() && !self.builder_document) {
            return true;
        }
        drop(state);
        let answer = {
            let _pause = HotkeyPause::new(&self.state);
            rfd::MessageDialog::new()
                .set_title("Unsaved macro")
                .set_description("Save the macro before continuing?")
                .set_buttons(rfd::MessageButtons::YesNoCancel)
                .set_level(rfd::MessageLevel::Warning)
                .show()
        };
        match answer {
            rfd::MessageDialogResult::Yes => {
                self.save();
                // Saving can be cancelled or fail, which leaves the recording unsaved.
                !self.state.lock().expect("state lock poisoned").dirty
            }
            rfd::MessageDialogResult::No => true,
            _ => false,
        }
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
            file.validate_with_hotkeys(self.hotkeys)?;
            Ok(file)
        })();
        match result {
            Ok(file) => {
                if let Err(error) = self.load_macro(file, path) {
                    self.set_message(format!("Could not open macro: {error}"));
                }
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
        let file = if self.builder_document {
            match self.builder_file() {
                Ok(file) => file,
                Err(error) => {
                    self.set_message(format!("Could not save macro: {error}"));
                    return;
                }
            }
        } else {
            MacroFile::new(
                self.state
                    .lock()
                    .expect("state lock poisoned")
                    .events
                    .clone(),
            )
        };
        let result = file
            .validate_with_hotkeys(self.hotkeys)
            .and_then(|()| serde_json::to_vec_pretty(&file).map_err(|e| e.to_string()))
            .and_then(|bytes| fs::write(&path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                self.builder_dirty = false;
                let mut state = self.state.lock().expect("state lock poisoned");
                state.dirty = false;
                state.message = format!("Saved {} events.", state.events.len());
                self.path = Some(path);
            }
            Err(error) => self.set_message(format!("Could not save macro: {error}")),
        }
    }

    fn builder_file(&self) -> Result<MacroFile, String> {
        let (events, _) = builder::compile(&self.builder_actions)?;
        let mut file = MacroFile::new(events);
        file.actions = Some(self.builder_actions.clone());
        Ok(file)
    }

    fn load_macro(&mut self, file: MacroFile, path: PathBuf) -> Result<(), String> {
        let actions = match file.actions {
            Some(actions) => Some(actions),
            None if self.builder_mode => Some(builder::from_recording(&file.events)?),
            None => None,
        };
        let duration = actions
            .as_ref()
            .map(|actions| builder::compile(actions).map(|(_, duration)| duration))
            .transpose()?;
        self.builder_document = actions.is_some();
        self.builder_actions = actions.unwrap_or_default();
        self.builder_duration = duration.unwrap_or(0);
        self.builder_dirty = false;
        let mut state = self.state.lock().expect("state lock poisoned");
        state.events = file.events;
        state.dirty = false;
        state.builder_has_actions = self.builder_document && !self.builder_actions.is_empty();
        state.message = format!("Loaded {} events.", state.events.len());
        self.path = Some(path);
        Ok(())
    }

    fn switch_mode(&mut self, builder_mode: bool) -> Result<(), String> {
        let mut state = self.state.lock().expect("state lock poisoned");
        if state.mode != Mode::Idle {
            return Err("Stop recording or playback before switching modes.".into());
        }
        if builder_mode {
            if !self.builder_document {
                self.builder_actions = builder::from_recording(&state.events)?;
                self.builder_document = true;
            }
            self.builder_dirty = state.dirty;
        } else if self.builder_document {
            let (events, duration) = builder::compile(&self.builder_actions)?;
            state.events = events;
            self.builder_duration = duration;
            state.dirty = self.builder_dirty;
        }
        state.builder_has_actions =
            self.builder_document && (!self.builder_actions.is_empty() || self.builder_dirty);
        state.builder_mode = builder_mode;
        state.cancel_builder_capture();
        state.message = if builder_mode {
            "Macro builder ready."
        } else {
            "Recorder ready."
        }
        .into();
        self.builder_mode = builder_mode;
        Ok(())
    }

    fn sync_recording_generation(&mut self) {
        let generation = self
            .state
            .lock()
            .expect("state lock poisoned")
            .recording_generation;
        if generation != self.recording_generation {
            self.recording_generation = generation;
            self.builder_document = false;
            self.builder_actions.clear();
            self.builder_dirty = false;
            self.builder_duration = 0;
            self.path = None;
        }
    }

    fn play(&mut self, ctx: &egui::Context) {
        let builder_file = if self.builder_document {
            if self.builder_actions.is_empty() {
                self.set_message("Add an action or open a builder macro first.");
                return;
            }
            match self.builder_file() {
                Ok(file) => Some(file),
                Err(error) => {
                    self.set_message(format!("Cannot play macro: {error}"));
                    return;
                }
            }
        } else {
            None
        };
        let mut state = self.state.lock().expect("state lock poisoned");
        if state.mode != Mode::Idle {
            return;
        }
        if !self.builder_document && state.events.is_empty() {
            state.message = "Record or open a macro first.".into();
            return;
        }
        let file = builder_file.unwrap_or_else(|| MacroFile::new(state.events.clone()));
        if let Err(error) = file.validate_with_hotkeys(self.hotkeys) {
            state.message = format!("Cannot play macro: {error}");
            return;
        }
        self.cancel.store(false, Ordering::SeqCst);
        state.mode = Mode::Playing;
        state.message = format!(
            "Playing in {} seconds. Press {} to stop.",
            self.delay, self.hotkeys.playback
        );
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

    fn show_repeat_dialog(&mut self, ctx: &egui::Context, enabled: bool) {
        if !self.repeat_custom_open {
            return;
        }
        let mut custom_repeats = self.custom_repeats;
        let mut apply = false;
        let mut close = false;
        egui::Window::new("Custom repeats")
            .open(&mut self.repeat_custom_open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.label("Number of times to play the recording:");
                    ui.add(
                        egui::DragValue::new(&mut custom_repeats)
                            .range(1..=u32::MAX)
                            .suffix("×"),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Apply").clicked() {
                            apply = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            });
        if apply {
            self.custom_repeats = custom_repeats;
            self.repeats = Some(custom_repeats);
            self.repeat_custom_open = false;
        } else if close {
            self.repeat_custom_open = false;
        }
    }

    fn process_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::PlayRequested => self.play(ctx),
                Message::ListenerFailed(error) => {
                    self.listener_failed = true;
                    let mut state = self.state.lock().expect("state lock poisoned");
                    state.cancel_builder_capture();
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
                        self.close_after_playback = false;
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
            let can_install = state.mode == Mode::Idle
                && !state.dirty
                && !self.builder_dirty
                && !state.builder_capturing();
            drop(state);
            if can_install {
                if let Some(update) = self.available_update.clone() {
                    self.install_update(update, ctx);
                }
            }
        }
    }

    fn apply_hotkey(&mut self, target: HotkeyTarget, hotkey: Hotkey) {
        let selected = self.hotkeys.with(target, hotkey);
        if let Err(error) = selected.validate() {
            self.hotkey_status = error.to_string();
            return;
        }
        let settings = updater::Settings {
            auto_updates: self.auto_updates,
            hotkeys: selected,
            builder_mode: self.builder_mode,
        };
        match updater::save_settings(&settings) {
            Ok(()) => {
                self.hotkeys = selected;
                self.state
                    .lock()
                    .expect("state lock poisoned")
                    .set_hotkeys(selected);
                self.hotkey_status = format!("Hotkey set to {hotkey}.");
            }
            Err(error) => self.hotkey_status = format!("Could not save hotkeys: {error}"),
        }
    }

    fn update_settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Mode");
        let can_change_mode = self.state.lock().expect("state lock poisoned").mode == Mode::Idle;
        let mut selected_mode = self.builder_mode;
        ui.add_enabled_ui(can_change_mode, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut selected_mode, false, "Recorder");
                ui.selectable_value(&mut selected_mode, true, "Macro builder");
            });
        });
        if selected_mode != self.builder_mode {
            let _pause = HotkeyPause::new(&self.state);
            let previous_mode = self.builder_mode;
            let settings = updater::Settings {
                auto_updates: self.auto_updates,
                hotkeys: self.hotkeys,
                builder_mode: selected_mode,
            };
            match self.switch_mode(selected_mode) {
                Ok(()) => match updater::save_settings(&settings) {
                    Ok(()) => self.mode_status.clear(),
                    Err(error) => {
                        if let Err(rollback) = self.switch_mode(previous_mode) {
                            self.mode_status = format!("Could not save mode: {error}. Could not restore previous mode: {rollback}");
                        } else {
                            self.mode_status = format!("Could not save mode: {error}");
                        }
                    }
                },
                Err(error) => self.mode_status = format!("Could not switch mode: {error}"),
            }
        }
        if !can_change_mode {
            ui.small("Stop recording or playback before switching modes.");
        }
        ui.label(&self.mode_status);
        ui.separator();
        ui.heading("Hotkeys");
        let can_change_hotkeys = self.state.lock().expect("state lock poisoned").mode == Mode::Idle;
        let capturing = self.state.lock().expect("state lock poisoned").capturing();
        ui.add_enabled_ui(can_change_hotkeys || capturing.is_some(), |ui| {
            for (target, label) in [
                (HotkeyTarget::Record, "Start / stop recording"),
                (HotkeyTarget::Playback, "Play / stop playback"),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    let active = capturing == Some(target);
                    let text = if active {
                        "Press new hotkey... (Esc to cancel)".to_owned()
                    } else {
                        self.hotkeys.get(target).to_string()
                    };
                    let response = ui.add_sized([210.0, 24.0], egui::Button::new(text));
                    if response.clicked() {
                        let mut state = self.state.lock().expect("state lock poisoned");
                        if active {
                            state.cancel_capture();
                        } else {
                            state.start_capture(target);
                            self.hotkey_status.clear();
                        }
                        drop(state);
                        ui.memory_mut(|memory| memory.surrender_focus(response.id));
                    }
                    if ui.button("Reset").clicked() {
                        self.apply_hotkey(target, Hotkeys::default().get(target));
                    }
                });
            }
        });
        if !can_change_hotkeys && capturing.is_none() {
            ui.small("Stop recording or playback before changing hotkeys.");
        }
        let captured = self
            .state
            .lock()
            .expect("state lock poisoned")
            .take_captured();
        if let Some((target, hotkey)) = captured {
            self.apply_hotkey(target, hotkey);
        }
        if capturing.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        ui.label(&self.hotkey_status);
        ui.separator();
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
                hotkeys: self.hotkeys,
                builder_mode: self.builder_mode,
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
                let can_install = state.mode == Mode::Idle
                    && !state.dirty
                    && !self.builder_dirty
                    && !state.builder_capturing();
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
                .with_inner_size([500.0, 440.0])
                .with_min_inner_size([390.0, 300.0]),
            |child_ctx, class| {
                if class == egui::ViewportClass::Embedded {
                    egui::Window::new("Settings")
                        .open(&mut open)
                        .show(child_ctx, |ui| {
                            egui::ScrollArea::vertical()
                                .show(ui, |ui| self.update_settings_ui(ui, ctx));
                        });
                } else {
                    egui::CentralPanel::default().show(child_ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .show(ui, |ui| self.update_settings_ui(ui, ctx));
                    });
                    if child_ctx.input(|input| input.viewport().close_requested()) {
                        open = false;
                    }
                }
            },
        );
        if !open {
            self.state
                .lock()
                .expect("state lock poisoned")
                .cancel_capture();
        }
        self.settings_open = open;
    }

    fn process_builder_capture(&mut self) {
        let captured = self
            .state
            .lock()
            .expect("state lock poisoned")
            .take_builder_captured();
        match captured {
            Some(BuilderCaptured::Position(index, x, y)) => {
                let updated = match self.builder_actions.get_mut(index) {
                    Some(Action::Click {
                        x: old_x, y: old_y, ..
                    }) => {
                        *old_x = x;
                        *old_y = y;
                        true
                    }
                    Some(Action::Recorded {
                        event: rdev::EventType::MouseMove { x: old_x, y: old_y },
                        ..
                    }) => {
                        *old_x = x as f64;
                        *old_y = y as f64;
                        true
                    }
                    _ => false,
                };
                if updated {
                    self.builder_dirty = true;
                    self.state.lock().expect("state lock poisoned").dirty = true;
                    self.set_message(format!("Click location set to {x}, {y}."));
                }
            }
            Some(BuilderCaptured::Key(index, key)) => {
                if let Some(Action::Key { key: old_key }) = self.builder_actions.get_mut(index) {
                    *old_key = key;
                    self.builder_dirty = true;
                    self.state.lock().expect("state lock poisoned").dirty = true;
                    self.set_message(format!("Key set to {key}."));
                }
            }
            Some(BuilderCaptured::Cancelled) => self.set_message("Selection cancelled."),
            None => {}
        }
    }

    fn show_builder(&mut self, ctx: &egui::Context) {
        let (mode, message, capturing) = {
            let state = self.state.lock().expect("state lock poisoned");
            (state.mode, state.message.clone(), state.builder_capturing())
        };
        let enabled = mode == Mode::Idle && !capturing;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.image((self.logo.id(), egui::vec2(48.0, 48.0)));
                ui.vertical(|ui| {
                    ui.heading("ClickCraft — Macro builder");
                    ui.label(format!("{} actions{}", self.builder_actions.len(), if self.builder_dirty { " · Unsaved" } else { "" }));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(SETTINGS_ICON).size(22.0))).on_hover_text("Settings").clicked() {
                        self.settings_open = true;
                    }
                });
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(enabled, egui::Button::new("+ Mouse click")).clicked() {
                    self.builder_actions.push(Action::Click { button: rdev::Button::Left, x: 0, y: 0 });
                    self.builder_dirty = true;
                }
                if ui.add_enabled(enabled, egui::Button::new("+ Key press")).clicked() {
                    self.builder_actions.push(Action::Key { key: Hotkey::new(rdev::Key::Return, Default::default()) });
                    self.builder_dirty = true;
                }
                if ui.add_enabled(enabled, egui::Button::new("+ Wait")).clicked() {
                    self.builder_actions.push(Action::Wait { ms: 500 });
                    self.builder_dirty = true;
                }
                ui.label("Drag the handle to reorder.");
            });
            let mut remove = None;
            let mut reorder = None;
            let mut drop_target = None;
            let mut capture = None;
            egui::Frame::new().fill(Color32::from_rgb(48, 59, 72)).inner_margin(8.0).show(ui, |ui| {
                *ui.visuals_mut() = egui::Visuals::dark();
                let available = (ui.available_height() - 115.0).max(85.0);
                let len = self.builder_actions.len();
                egui::ScrollArea::vertical().id_salt("builder-actions").max_height(available).show_rows(ui, 52.0, len.max(1), |ui, range| {
                    if len == 0 {
                        ui.label("Add an action to start building your macro.");
                    }
                    for index in range.filter(|&index| index < len) {
                        let action = &mut self.builder_actions[index];
                        let row = ui.push_id(index, |ui| ui.allocate_ui(egui::vec2(ui.available_width(), 52.0), |ui| {
                            ui.horizontal_wrapped(|ui| {
                            let handle = ui.add_enabled(enabled, egui::Label::new("::").sense(egui::Sense::drag())).on_hover_text("Drag to reorder");
                            if handle.drag_started() {
                                self.builder_drag = Some(index);
                            }
                            ui.label(format!("{}.", index + 1));
                            ui.add_enabled_ui(enabled, |ui| {
                                match action {
                                    Action::Click { button, x, y } => {
                                        ui.strong("Mouse click");
                                        egui::ComboBox::from_id_salt(("button", index))
                                            .selected_text(format!("{button:?}"))
                                            .show_ui(ui, |ui| {
                                                for choice in [rdev::Button::Left, rdev::Button::Right, rdev::Button::Middle] {
                                                    if ui.selectable_value(button, choice, format!("{choice:?}")).changed() {
                                                        self.builder_dirty = true;
                                                    }
                                                }
                                            });
                                        ui.label("X");
                                        self.builder_dirty |= ui.add(egui::DragValue::new(x)).changed();
                                        ui.label("Y");
                                        self.builder_dirty |= ui.add(egui::DragValue::new(y)).changed();
                                        if ui.button("Pick location").clicked() {
                                            capture = Some(BuilderCapture::Position(index));
                                        }
                                    }
                                    Action::Key { key } => {
                                        ui.strong("Key press");
                                        ui.label(key.to_string());
                                        if ui.button("Choose key").clicked() {
                                            capture = Some(BuilderCapture::Key(index));
                                        }
                                        if ui.button("Esc key").on_hover_text("Use Escape as the key").clicked() {
                                            *key = Hotkey::new(rdev::Key::Escape, Default::default());
                                            self.builder_dirty = true;
                                        }
                                    }
                                    Action::Wait { ms } => {
                                        ui.strong("Wait");
                                        self.builder_dirty |= ui.add(egui::DragValue::new(ms).range(1..=86_400_000).suffix(" ms")).changed();
                                    }
                                    Action::Recorded { event, delay_ms } => {
                                        match event {
                                            rdev::EventType::MouseMove { x, y } => {
                                                ui.strong("Recorded mouse move");
                                                ui.label("X");
                                                self.builder_dirty |= ui.add(egui::DragValue::new(x)).changed();
                                                ui.label("Y");
                                                self.builder_dirty |= ui.add(egui::DragValue::new(y)).changed();
                                                if ui.button("Pick location").clicked() {
                                                    capture = Some(BuilderCapture::Position(index));
                                                }
                                            }
                                            _ => { ui.strong(format!("Recorded {event:?}")); }
                                        }
                                        ui.label("After");
                                        self.builder_dirty |= ui.add(egui::DragValue::new(delay_ms).range(0..=86_400_000).suffix(" ms")).changed();
                                    }
                                }
                                if ui.add_enabled(index > 0, egui::Button::new("↑")).on_hover_text("Move up").clicked() {
                                    reorder = Some((index, index - 1));
                                }
                                if ui.add_enabled(index + 1 < len, egui::Button::new("↓")).on_hover_text("Move down").clicked() {
                                    reorder = Some((index, index + 1));
                                }
                                if ui.button("Remove").clicked() {
                                    remove = Some(index);
                                }
                            });
                            });
                        })).inner;
                        if ctx.input(|input| input.pointer.hover_pos().is_some_and(|p| row.response.rect.contains(p) && ui.clip_rect().contains(p))) {
                            drop_target = Some(index);
                        }
                    }
                });
            });
            if ctx.input(|input| input.pointer.any_released()) {
                if let (Some(from), Some(to)) = (self.builder_drag.take(), drop_target) {
                    reorder = Some((from, to));
                }
            }
            if let Some((from, to)) = reorder {
                if from != to {
                    builder::reorder(&mut self.builder_actions, from, to);
                    self.builder_dirty = true;
                }
            }
            if let Some(index) = remove {
                self.builder_actions.remove(index);
                self.builder_dirty = true;
            }
            {
                let mut state = self.state.lock().expect("state lock poisoned");
                state.dirty = self.builder_dirty;
                state.builder_has_actions = !self.builder_actions.is_empty() || self.builder_dirty;
            }
            if let Some(capture) = capture {
                if self.listener_failed {
                    self.set_message("Global input is unavailable; check permissions and restart ClickCraft.");
                } else {
                    self.state.lock().expect("state lock poisoned").start_builder_capture(capture);
                    self.set_message(match capture {
                        BuilderCapture::Position(_) => "Left-click a screen location (the click reaches that app), or press Esc to cancel.",
                        BuilderCapture::Key(_) => "Press a key or key combination, or press Esc to cancel.",
                    });
                }
            }
            ui.horizontal_wrapped(|ui| {
                if mode == Mode::Playing {
                    if ui.button("Stop").clicked() { self.cancel.store(true, Ordering::SeqCst); }
                } else if ui.add_enabled(enabled && !self.builder_actions.is_empty(), egui::Button::new("Play")).clicked() {
                    self.play(ctx);
                }
                if ui.add_enabled(enabled, egui::Button::new("Open")).clicked() { self.open(); }
                if ui.add_enabled(enabled && (self.builder_dirty || !self.builder_actions.is_empty()), egui::Button::new("Save")).clicked() { self.save(); }
                if ui.add_enabled(enabled && (self.builder_dirty || !self.builder_actions.is_empty()), egui::Button::new("Clear")).clicked() && self.confirm_discard() {
                    self.builder_actions.clear();
                    self.builder_dirty = false;
                    self.path = None;
                    let mut state = self.state.lock().expect("state lock poisoned");
                    state.events.clear();
                    state.dirty = false;
                    state.builder_has_actions = false;
                    drop(state);
                    self.set_message("Builder macro cleared.");
                }
                ui.add_enabled_ui(enabled, |ui| {
                    ui.label("Speed");
                    ui.add(egui::Slider::new(&mut self.speed, 0.25..=4.0).suffix("×"));
                    ui.label("Repeat");
                    egui::ComboBox::from_id_salt("builder-repeat").selected_text(repeat_label(self.repeats)).show_ui(ui, |ui| {
                        for count in [1, 2, 5, 10, 25, 100] {
                            ui.selectable_value(&mut self.repeats, Some(count), repeat_label(Some(count)));
                        }
                        ui.selectable_value(&mut self.repeats, None, "Continuous");
                        if ui.button("Custom...").clicked() {
                            if let Some(repeats) = self.repeats { self.custom_repeats = repeats; }
                            self.repeat_custom_open = true;
                        }
                    });
                    ui.label("Delay");
                    ui.add(egui::DragValue::new(&mut self.delay).range(0..=60).suffix(" s"));
                });
            });
            ui.label(RichText::new(message).strong());
            ui.small(format!("{}  Play / stop playback", self.hotkeys.playback));
        });
        self.show_repeat_dialog(ctx, enabled);
        self.show_settings(ctx);
    }
}

impl eframe::App for ClickCraft {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_recording_generation();
        self.process_builder_capture();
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

        if self.builder_mode {
            self.show_builder(ctx);
            return;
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
        let has_macro = count > 0 || (self.builder_document && !self.builder_actions.is_empty());
        let duration = if self.builder_document {
            self.builder_duration
        } else {
            duration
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
                if toolbar_button(
                    ui,
                    !self.listener_failed && mode != Mode::Playing,
                    if mode == Mode::Recording { "Stop" } else { "Record" },
                    &format!(
                        "{} recording ({})",
                        if mode == Mode::Recording { "Stop" } else { "Start" },
                        self.hotkeys.record
                    ),
                    if mode == Mode::Recording { ToolbarIcon::Stop } else { ToolbarIcon::Record },
                ) {
                    self.state.lock().expect("state lock poisoned").toggle_recording();
                }
                if mode == Mode::Playing {
                    if toolbar_button(
                        ui,
                        true,
                        "Stop",
                        &format!("Stop playback ({})", self.hotkeys.playback),
                        ToolbarIcon::Stop,
                    ) {
                        self.cancel.store(true, Ordering::SeqCst);
                    }
                } else if toolbar_button(
                    ui,
                    mode == Mode::Idle && has_macro,
                    "Play",
                    &format!("Play recording ({})", self.hotkeys.playback),
                    ToolbarIcon::Play,
                ) {
                    self.play(ctx);
                }
                if toolbar_button(ui, mode == Mode::Idle, "Open", "Open recording", ToolbarIcon::Open) {
                    self.open();
                }
                if toolbar_button(ui, mode == Mode::Idle && has_macro, "Save", "Save recording", ToolbarIcon::Save) {
                    self.save();
                }
                if toolbar_button(ui, mode == Mode::Idle && has_macro, "Clear", "Clear recording", ToolbarIcon::Clear) {
                    if self.confirm_discard() {
                        let mut state = self.state.lock().expect("state lock poisoned");
                        state.events.clear();
                        state.dirty = false;
                        state.builder_has_actions = false;
                        state.message = "Recording cleared.".into();
                        self.builder_document = false;
                        self.builder_actions.clear();
                        self.builder_dirty = false;
                        self.builder_duration = 0;
                        self.path = None;
                    }
                }
            });
            ui.add_space(12.0);
            ui.add_enabled_ui(mode == Mode::Idle, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Speed");
                    ui.add(egui::Slider::new(&mut self.speed, 0.25..=4.0).suffix("×"));
                    ui.label("Repeat");
                    egui::ComboBox::from_id_salt("repeat-mode")
                        .selected_text(repeat_label(self.repeats))
                        .show_ui(ui, |ui| {
                            for (count, label) in [
                                (1, "1× (no loop)"),
                                (2, "2×"),
                                (5, "5×"),
                                (10, "10×"),
                                (25, "25×"),
                                (100, "100×"),
                            ] {
                                ui.selectable_value(&mut self.repeats, Some(count), label);
                            }
                            ui.separator();
                            ui.selectable_value(&mut self.repeats, None, "Continuous");
                            ui.separator();
                            if ui.button("Custom...").clicked() {
                                if let Some(repeats) = self.repeats {
                                    self.custom_repeats = repeats;
                                }
                                self.repeat_custom_open = true;
                            }
                        });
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
            ui.label(format!(
                "{}  Start / stop recording     {}  Play / stop playback",
                self.hotkeys.record, self.hotkeys.playback
            ));
            ui.small(format!(
                "Use {} to stop recording without capturing clicks on ClickCraft.",
                self.hotkeys.record
            ));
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
        self.show_repeat_dialog(ctx, mode == Mode::Idle);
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

    fn test_app(ctx: &egui::Context) -> ClickCraft {
        let logo = ctx.load_texture(
            "test-logo",
            egui::ColorImage::new([1, 1], Color32::WHITE),
            egui::TextureOptions::default(),
        );
        let (tx, rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        ClickCraft {
            logo,
            state: Arc::new(Mutex::new(State::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
            path: None,
            speed: 1.0,
            repeats: Some(1),
            custom_repeats: 1,
            repeat_custom_open: false,
            delay: 3,
            listener_failed: false,
            close_after_playback: false,
            settings_open: false,
            auto_updates: false,
            hotkeys: Hotkeys::default(),
            hotkey_status: String::new(),
            update_status: "Automatic updates are disabled.".into(),
            available_update: None,
            update_tx,
            update_rx,
            auto_install_pending: false,
            builder_mode: false,
            builder_actions: Vec::new(),
            builder_dirty: false,
            builder_document: false,
            recording_generation: 0,
            builder_duration: 0,
            builder_drag: None,
            mode_status: String::new(),
        }
    }

    #[test]
    fn toolbar_buttons_fit_and_respect_enabled_state() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(620.0, 360.0));
        let mut clicked = false;
        let mut render = |events, enabled| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        clicked = toolbar_button(
                            ui,
                            enabled,
                            "Record",
                            "Start recording",
                            ToolbarIcon::Record,
                        );
                        toolbar_button(ui, false, "Play", "Play recording", ToolbarIcon::Play);
                        toolbar_button(ui, true, "Open", "Open recording", ToolbarIcon::Open);
                        toolbar_button(ui, false, "Save", "Save recording", ToolbarIcon::Save);
                        toolbar_button(ui, false, "Clear", "Clear recording", ToolbarIcon::Clear);
                        assert!(ui.min_rect().right() <= screen.right());
                    });
                });
            });
            clicked
        };
        let pos = egui::pos2(45.0, 35.0);
        let press = || {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let release = || {
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        render(vec![], false);
        render(press(), false);
        assert!(!render(release(), false));
        render(vec![], true);
        render(press(), true);
        assert!(render(release(), true));
    }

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
        let mut app = test_app(&ctx);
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
        assert!(text.iter().any(|label| label == "Start / stop recording"));
        assert!(text.iter().any(|label| label == "Play / stop playback"));
        assert!(text.iter().any(|label| label == "Check now"));
        assert!(text
            .iter()
            .any(|label| label == "Automatically install updates when idle"));
        app.settings_open = false;
        assert!(render(&mut app).is_empty());
    }

    #[test]
    fn builder_rows_can_be_dragged_to_reorder() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.builder_mode = true;
        app.builder_actions = vec![Action::Wait { ms: 100 }, Action::Wait { ms: 200 }];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 390.0));
        let run = |app: &mut ClickCraft, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| app.show_builder(ctx),
            )
        };
        let _ = run(&mut app, vec![]);
        let output = run(&mut app, vec![]);
        let handles: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "::" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .collect();
        assert_eq!(handles.len(), 2);
        let first = handles[0];
        let second = handles[1];
        let _ = run(
            &mut app,
            vec![
                egui::Event::PointerMoved(first),
                egui::Event::PointerButton {
                    pos: first,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let _ = run(&mut app, vec![egui::Event::PointerMoved(second)]);
        let _ = run(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: second,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(
            app.builder_actions,
            vec![Action::Wait { ms: 200 }, Action::Wait { ms: 100 }]
        );
        assert!(app.builder_dirty);
    }

    #[test]
    fn builder_controls_remain_visible_at_minimum_window_size() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.builder_mode = true;
        app.builder_actions = vec![Action::Wait { ms: 500 }; 8];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(620.0, 360.0));
        let render = |app: &mut ClickCraft| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.show_builder(ctx),
            )
        };
        let _ = render(&mut app);
        let output = render(&mut app);
        for label in [
            "Play",
            "Open",
            "Save",
            "Clear",
            "Ready. Press F8 to record.",
        ] {
            let visible = output.shapes.iter().any(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    screen.contains_rect(rect) && shape.clip_rect.contains_rect(rect)
                }
                _ => false,
            });
            assert!(visible, "{label} is not fully visible");
        }
    }

    #[test]
    fn loaded_recording_and_edits_carry_between_modes() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let events = vec![
            macro_file::TimedEvent {
                at_ms: 10,
                event: rdev::EventType::MouseMove { x: 10.0, y: 20.0 },
            },
            macro_file::TimedEvent {
                at_ms: 20,
                event: rdev::EventType::ButtonPress(rdev::Button::Left),
            },
            macro_file::TimedEvent {
                at_ms: 90,
                event: rdev::EventType::ButtonRelease(rdev::Button::Left),
            },
        ];
        let path = PathBuf::from("recording.clickcraft");
        app.load_macro(MacroFile::new(events.clone()), path.clone())
            .unwrap();
        app.switch_mode(true).unwrap();
        assert_eq!(builder::compile(&app.builder_actions).unwrap().0, events);
        assert_eq!(app.path.as_ref(), Some(&path));
        app.builder_actions.push(Action::Wait { ms: 500 });
        app.builder_dirty = true;
        app.switch_mode(false).unwrap();
        assert!(app.state.lock().unwrap().dirty);
        assert_eq!(app.state.lock().unwrap().events, events);
        assert_eq!(app.builder_duration, 590);
        assert_eq!(
            app.builder_file().unwrap().actions.as_ref(),
            Some(&app.builder_actions)
        );
        app.switch_mode(true).unwrap();
        assert!(app.builder_dirty);
        assert!(matches!(
            app.builder_actions.last(),
            Some(Action::Wait { ms: 500 })
        ));
        assert_eq!(app.path.as_ref(), Some(&path));
    }

    #[test]
    fn both_modes_open_both_macro_types_and_new_recording_replaces_builder() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.switch_mode(true).unwrap();
        let events = vec![macro_file::TimedEvent {
            at_ms: 5,
            event: rdev::EventType::KeyPress(rdev::Key::KeyA),
        }];
        app.load_macro(
            MacroFile::new(events.clone()),
            PathBuf::from("recorded.clickcraft"),
        )
        .unwrap();
        assert_eq!(builder::compile(&app.builder_actions).unwrap().0, events);
        let actions = vec![Action::Wait { ms: 250 }];
        let mut file = MacroFile::new(vec![]);
        file.actions = Some(actions.clone());
        app.switch_mode(false).unwrap();
        app.load_macro(file, PathBuf::from("builder.clickcraft"))
            .unwrap();
        assert_eq!(app.builder_file().unwrap().actions, Some(actions.clone()));
        assert_eq!(app.builder_duration, 250);
        {
            let mut state = app.state.lock().unwrap();
            state.dirty = true;
            state.toggle_recording();
            assert_eq!(state.mode, Mode::Idle);
            state.dirty = false;
            state.toggle_recording();
            assert_eq!(state.mode, Mode::Recording);
            state.toggle_recording();
        }
        app.sync_recording_generation();
        assert!(!app.builder_document);
        assert!(app.builder_actions.is_empty());
        assert!(app.path.is_none());
    }

    #[test]
    fn recorded_rows_are_virtualized() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.builder_mode = true;
        app.builder_actions = vec![
            Action::Recorded {
                event: rdev::EventType::KeyPress(rdev::Key::KeyA),
                delay_ms: 1,
            };
            10_000
        ];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 390.0));
        let render = |app: &mut ClickCraft| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.show_builder(ctx),
            )
        };
        let _ = render(&mut app);
        let output = render(&mut app);
        let rows = output.shapes.iter().filter(|shape| matches!(
            &shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Recorded KeyPress(KeyA)"
        )).count();
        assert!(
            rows > 0 && rows < 20,
            "expected only visible rows, got {rows}"
        );
    }
}
