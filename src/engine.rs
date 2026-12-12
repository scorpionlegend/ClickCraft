use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use device_query::{DeviceQuery, DeviceState};
use rdev::{Button, EventType, Key};

use crate::{
    hotkey::{is_modifier, Hotkey, HotkeyTarget, Hotkeys, Modifiers},
    macro_file::{MacroFile, TimedEvent},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Idle,
    Recording,
    Playing,
}

pub struct State {
    pub mode: Mode,
    pub events: Vec<TimedEvent>,
    pub message: String,
    pub dirty: bool,
    pub suspend_hotkeys: bool,
    pub hotkeys: Hotkeys,
    pub builder_mode: bool,
    pub builder_has_actions: bool,
    pub recording_generation: u64,
    started: Option<Instant>,
    record_hotkey_down: bool,
    playback_hotkey_down: bool,
    held: HashSet<Key>,
    capture: Option<HotkeyTarget>,
    captured: Option<(HotkeyTarget, Hotkey)>,
    builder_capture: Option<BuilderCapture>,
    builder_captured: Option<BuilderCaptured>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuilderCapture {
    Position(usize),
    Key(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuilderCaptured {
    Position(usize, i32, i32),
    Key(usize, Hotkey),
    Cancelled,
}

impl Default for State {
    fn default() -> Self {
        Self {
            mode: Mode::Idle,
            events: Vec::new(),
            message: "Ready. Press F8 to record.".into(),
            dirty: false,
            suspend_hotkeys: false,
            hotkeys: Hotkeys::default(),
            builder_mode: false,
            builder_has_actions: false,
            recording_generation: 0,
            started: None,
            record_hotkey_down: false,
            playback_hotkey_down: false,
            held: HashSet::new(),
            capture: None,
            captured: None,
            builder_capture: None,
            builder_captured: None,
        }
    }
}

impl State {
    pub fn start_builder_capture(&mut self, capture: BuilderCapture) {
        self.builder_capture = Some(capture);
        self.builder_captured = None;
    }

    pub fn cancel_builder_capture(&mut self) {
        self.builder_capture = None;
        self.builder_captured = None;
    }

    pub fn builder_capturing(&self) -> bool {
        self.builder_capture.is_some() || self.builder_captured.is_some()
    }

    pub fn take_builder_captured(&mut self) -> Option<BuilderCaptured> {
        self.builder_captured.take()
    }

    pub fn start_capture(&mut self, target: HotkeyTarget) -> bool {
        if self.mode != Mode::Idle {
            return false;
        }
        self.capture = Some(target);
        self.captured = None;
        true
    }

    pub fn cancel_capture(&mut self) {
        self.capture = None;
        self.captured = None;
    }

    pub fn capturing(&self) -> Option<HotkeyTarget> {
        self.capture
    }

    pub fn take_captured(&mut self) -> Option<(HotkeyTarget, Hotkey)> {
        self.captured.take()
    }

    pub fn set_hotkeys(&mut self, hotkeys: Hotkeys) {
        self.hotkeys = hotkeys;
        self.record_hotkey_down = false;
        self.playback_hotkey_down = false;
    }

    pub fn toggle_recording(&mut self) {
        match self.mode {
            Mode::Idle => {
                if self.dirty && (!self.events.is_empty() || self.builder_has_actions) {
                    self.message =
                        "Save or clear the current recording before starting another.".into();
                    return;
                }
                self.events.clear();
                self.builder_has_actions = false;
                self.recording_generation = self.recording_generation.wrapping_add(1);
                self.started = Some(Instant::now());
                self.mode = Mode::Recording;
                self.dirty = true;
                self.message = format!("Recording... Press {} to stop.", self.hotkeys.record);
            }
            Mode::Recording => {
                self.mode = Mode::Idle;
                self.started = None;
                self.message = format!("Recording stopped: {} events.", self.events.len());
            }
            Mode::Playing => {}
        }
    }

    fn on_event(
        &mut self,
        event: EventType,
        pointer: Option<(i32, i32)>,
        cancel: &AtomicBool,
    ) -> bool {
        match event {
            EventType::KeyPress(key) if is_modifier(key) => {
                self.held.insert(key);
            }
            EventType::KeyRelease(key) if is_modifier(key) => {
                self.held.remove(&key);
            }
            _ => {}
        }
        let modifiers = Modifiers::from_keys(self.held.iter());

        if let Some(capture) = self.builder_capture {
            let captured = match (capture, event, pointer) {
                (_, EventType::KeyPress(Key::Escape), _) if modifiers.is_empty() => {
                    Some(BuilderCaptured::Cancelled)
                }
                (
                    BuilderCapture::Position(index),
                    EventType::ButtonPress(Button::Left),
                    Some((x, y)),
                ) => Some(BuilderCaptured::Position(index, x, y)),
                (BuilderCapture::Key(index), EventType::KeyPress(key), _)
                    if !is_modifier(key) && !matches!(key, Key::Unknown(_) | Key::Function) =>
                {
                    Some(BuilderCaptured::Key(index, Hotkey::new(key, modifiers)))
                }
                _ => None,
            };
            if let Some(captured) = captured {
                self.builder_capture = None;
                self.builder_captured = Some(captured);
            }
            return false;
        }
        if self.builder_captured.is_some() {
            return false;
        }

        if let Some(target) = self.capture {
            if let EventType::KeyPress(key) = event {
                if !is_modifier(key) {
                    if key == Key::Escape && modifiers.is_empty() {
                        self.capture = None;
                    } else {
                        self.capture = None;
                        self.captured = Some((target, Hotkey::new(key, modifiers)));
                    }
                }
            }
            return false;
        }

        match event {
            EventType::KeyPress(key) if self.hotkeys.record.matches(key, modifiers) => {
                if !self.record_hotkey_down {
                    self.record_hotkey_down = true;
                    if !self.suspend_hotkeys && !self.builder_mode {
                        let stopping = self.mode == Mode::Recording;
                        self.toggle_recording();
                        if stopping {
                            // Drop the modifiers pressed as part of the hotkey.
                            while matches!(
                                self.events.last(),
                                Some(TimedEvent { event: EventType::KeyPress(k), .. })
                                    if self.held.contains(k) && is_modifier(*k)
                            ) {
                                self.events.pop();
                            }
                        }
                    }
                }
                return false;
            }
            EventType::KeyRelease(key)
                if self.record_hotkey_down && key == self.hotkeys.record.key =>
            {
                self.record_hotkey_down = false;
                return false;
            }
            EventType::KeyPress(key) if self.hotkeys.playback.matches(key, modifiers) => {
                if !self.playback_hotkey_down {
                    self.playback_hotkey_down = true;
                    if self.suspend_hotkeys {
                        return false;
                    } else if self.mode == Mode::Playing {
                        cancel.store(true, Ordering::SeqCst);
                    } else if self.mode == Mode::Idle {
                        return true;
                    }
                }
                return false;
            }
            EventType::KeyRelease(key)
                if self.playback_hotkey_down && key == self.hotkeys.playback.key =>
            {
                self.playback_hotkey_down = false;
                return false;
            }
            _ => {}
        }

        if self.mode == Mode::Recording {
            let at_ms = self
                .started
                .expect("recording has a start time")
                .elapsed()
                .as_millis();
            if self.events.len() >= 999_999 || at_ms > 24 * 60 * 60 * 1000 {
                self.mode = Mode::Idle;
                self.started = None;
                self.message =
                    "Recording stopped: the macro size or duration limit was reached.".into();
            } else {
                if let (EventType::ButtonPress(_), Some((x, y))) = (event, pointer) {
                    self.events.push(TimedEvent {
                        at_ms: at_ms as u64,
                        event: EventType::MouseMove {
                            x: x as f64,
                            y: y as f64,
                        },
                    });
                }
                self.events.push(TimedEvent {
                    at_ms: at_ms as u64,
                    event,
                });
            }
        }
        false
    }
}

pub enum Message {
    PlayRequested,
    ListenerFailed(String),
    PlaybackFinished(Result<bool, String>),
}

pub fn start_listener(
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
    tx: Sender<Message>,
    ctx: eframe::egui::Context,
) {
    thread::spawn(move || {
        #[cfg(target_os = "linux")]
        if std::env::var("XDG_SESSION_TYPE")
            .is_ok_and(|session| session.eq_ignore_ascii_case("wayland"))
        {
            let _ = tx.send(Message::ListenerFailed(
                "Wayland global input is not supported. Sign in to an X11 session.".into(),
            ));
            ctx.request_repaint();
            return;
        }
        let Some(device) = DeviceState::checked_new() else {
            let _ = tx.send(Message::ListenerFailed(device_access_error().into()));
            ctx.request_repaint();
            return;
        };
        let callback_tx = tx.clone();
        let callback_ctx = ctx.clone();
        let result = rdev::listen(move |event| {
            let pointer = if matches!(event.event_type, EventType::ButtonPress(_)) {
                Some(device.get_mouse().coords)
            } else {
                None
            };
            if state.lock().expect("state lock poisoned").on_event(
                event.event_type,
                pointer,
                &cancel,
            ) {
                let _ = callback_tx.send(Message::PlayRequested);
            }
            callback_ctx.request_repaint();
        });
        let message = match result {
            Ok(()) => "Input listener stopped unexpectedly.".to_owned(),
            Err(error) => listener_error(&error),
        };
        let _ = tx.send(Message::ListenerFailed(message));
        ctx.request_repaint();
    });
}

fn device_access_error() -> &'static str {
    #[cfg(target_os = "macos")]
    return "Accessibility access is required. Enable ClickCraft (or its launching terminal) in Privacy & Security > Accessibility, then restart ClickCraft.";
    #[cfg(target_os = "linux")]
    return "Could not connect to the X11 display. Sign in to an X11 session and restart ClickCraft.";
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    "Could not access input devices. Check system permissions and restart ClickCraft."
}

fn listener_error(error: &rdev::ListenError) -> String {
    #[cfg(target_os = "macos")]
    return format!("Input listener failed: {error:?}. Check Accessibility and Input Monitoring permissions, then restart ClickCraft.");
    #[cfg(not(target_os = "macos"))]
    format!("Input listener failed: {error:?}. Check system permissions and display support.")
}

pub fn start_playback(
    macro_file: MacroFile,
    speed: f32,
    repeats: Option<u32>,
    delay: Duration,
    cancel: Arc<AtomicBool>,
    tx: Sender<Message>,
    ctx: eframe::egui::Context,
) {
    thread::spawn(move || {
        let duration = match &macro_file.actions {
            Some(actions) => crate::builder::compile(actions).map(|(_, duration)| duration),
            None => Ok(macro_file.events.last().map_or(0, |event| event.at_ms)),
        };
        let result = duration.and_then(|duration| {
            play(
                &macro_file.events,
                duration,
                speed,
                repeats,
                delay,
                &cancel,
                rdev::simulate,
            )
        });
        let _ = tx.send(Message::PlaybackFinished(result));
        ctx.request_repaint();
    });
}

fn wait_until(deadline: Instant, cancel: &AtomicBool) -> bool {
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return true;
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn play(
    events: &[TimedEvent],
    duration_ms: u64,
    speed: f32,
    repeats: Option<u32>,
    delay: Duration,
    cancel: &AtomicBool,
    mut simulate: impl FnMut(&EventType) -> Result<(), rdev::SimulateError>,
) -> Result<bool, String> {
    let mut keys = HashSet::<Key>::new();
    let mut buttons = HashSet::<Button>::new();
    let mut result = Ok(true);
    let mut iteration = 0_u32;
    'playback: loop {
        if repeats.is_some_and(|repeats| iteration >= repeats) {
            break;
        }
        let start = Instant::now()
            + if iteration == 0 {
                delay
            } else {
                Duration::ZERO
            };
        for event in events {
            let deadline =
                start + Duration::from_secs_f64(event.at_ms as f64 / 1000.0 / speed as f64);
            if !wait_until(deadline, cancel) {
                result = Ok(false);
                break 'playback;
            }
            if simulate(&event.event).is_err() {
                result = Err(format!(
                    "Could not simulate {:?}. Check permissions and input support.",
                    event.event
                ));
                break 'playback;
            }
            match event.event {
                EventType::KeyPress(key) => {
                    keys.insert(key);
                }
                EventType::KeyRelease(key) => {
                    keys.remove(&key);
                }
                EventType::ButtonPress(button) => {
                    buttons.insert(button);
                }
                EventType::ButtonRelease(button) => {
                    buttons.remove(&button);
                }
                _ => {}
            }
        }
        let end = start + Duration::from_secs_f64(duration_ms as f64 / 1000.0 / speed as f64);
        if !wait_until(end, cancel) {
            result = Ok(false);
            break;
        }
        // Release incomplete input at each repeat boundary.
        if let Err(error) = release_pressed(&mut keys, &mut buttons, &mut simulate) {
            result = Err(error);
            break;
        }
        iteration = iteration.saturating_add(1);
    }
    if let Err(error) = release_pressed(&mut keys, &mut buttons, &mut simulate) {
        result = Err(match result {
            Err(previous) => format!("{previous} {error}"),
            _ => error,
        });
    }
    result
}

fn release_pressed(
    keys: &mut HashSet<Key>,
    buttons: &mut HashSet<Button>,
    simulate: &mut impl FnMut(&EventType) -> Result<(), rdev::SimulateError>,
) -> Result<(), String> {
    let mut failed = Vec::new();
    for key in keys.drain() {
        if simulate(&EventType::KeyRelease(key)).is_err() {
            failed.push(format!("{key:?}"));
        }
    }
    for button in buttons.drain() {
        if simulate(&EventType::ButtonRelease(button)).is_err() {
            failed.push(format!("{button:?}"));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Could not release simulated inputs: {}.",
            failed.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_toggle_recording_and_are_not_recorded() {
        let mut state = State::default();
        let cancel = AtomicBool::new(false);
        state.on_event(EventType::KeyPress(Key::F8), None, &cancel);
        state.on_event(EventType::KeyPress(Key::F8), None, &cancel);
        state.on_event(EventType::KeyRelease(Key::F8), None, &cancel);
        state.on_event(EventType::KeyPress(Key::KeyA), None, &cancel);
        state.on_event(EventType::KeyPress(Key::F8), None, &cancel);
        assert_eq!(state.mode, Mode::Idle);
        assert_eq!(state.events.len(), 1);
        assert_eq!(state.events[0].event, EventType::KeyPress(Key::KeyA));
    }

    #[test]
    fn configured_hotkeys_control_recording_and_playback() {
        let hotkeys = Hotkeys {
            record: Hotkey::new(Key::F6, Modifiers::default()),
            playback: Hotkey::new(Key::F7, Modifiers::default()),
        };
        let mut state = State {
            hotkeys,
            ..State::default()
        };
        let cancel = AtomicBool::new(false);
        state.on_event(EventType::KeyPress(Key::F6), None, &cancel);
        state.on_event(EventType::KeyRelease(Key::F6), None, &cancel);
        state.on_event(EventType::KeyPress(Key::KeyA), None, &cancel);
        state.on_event(EventType::KeyPress(Key::F6), None, &cancel);
        assert_eq!(state.mode, Mode::Idle);
        assert_eq!(state.events.len(), 1);
        assert_eq!(state.events[0].event, EventType::KeyPress(Key::KeyA));

        assert!(state.on_event(EventType::KeyPress(Key::F7), None, &cancel));
        state.mode = Mode::Playing;
        state.on_event(EventType::KeyRelease(Key::F7), None, &cancel);
        state.on_event(EventType::KeyPress(Key::F7), None, &cancel);
        assert!(cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn cancellation_releases_pressed_inputs() {
        let cancel = AtomicBool::new(false);
        let events = vec![
            TimedEvent {
                at_ms: 0,
                event: EventType::KeyPress(Key::KeyA),
            },
            TimedEvent {
                at_ms: 1000,
                event: EventType::KeyRelease(Key::KeyA),
            },
        ];
        let mut sent = Vec::new();
        let result = play(
            &events,
            1000,
            1.0,
            Some(1),
            Duration::ZERO,
            &cancel,
            |event| {
                sent.push(*event);
                if sent.len() == 1 {
                    cancel.store(true, Ordering::SeqCst);
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(!result);
        assert_eq!(
            sent,
            vec![
                EventType::KeyPress(Key::KeyA),
                EventType::KeyRelease(Key::KeyA)
            ]
        );
    }

    #[test]
    fn finite_repeat_count_runs_each_iteration() {
        let cancel = AtomicBool::new(false);
        let events = vec![TimedEvent {
            at_ms: 0,
            event: EventType::MouseMove { x: 10.0, y: 20.0 },
        }];
        let mut sent = Vec::new();
        let result = play(&events, 0, 1.0, Some(3), Duration::ZERO, &cancel, |event| {
            sent.push(*event);
            Ok(())
        })
        .unwrap();
        assert!(result);
        assert_eq!(sent.len(), 3);
    }

    #[test]
    fn continuous_repeat_runs_until_cancelled() {
        let cancel = AtomicBool::new(false);
        let events = vec![TimedEvent {
            at_ms: 0,
            event: EventType::MouseMove { x: 10.0, y: 20.0 },
        }];
        let mut sent = Vec::new();
        let result = play(&events, 0, 1.0, None, Duration::ZERO, &cancel, |event| {
            sent.push(*event);
            if sent.len() == 3 {
                cancel.store(true, Ordering::SeqCst);
            }
            Ok(())
        })
        .unwrap();
        assert!(!result);
        assert_eq!(sent.len(), 3);
    }

    #[test]
    fn simulation_failure_releases_pressed_inputs() {
        let cancel = AtomicBool::new(false);
        let events = vec![
            TimedEvent {
                at_ms: 0,
                event: EventType::ButtonPress(Button::Left),
            },
            TimedEvent {
                at_ms: 0,
                event: EventType::KeyPress(Key::KeyA),
            },
        ];
        let mut sent = Vec::new();
        let result = play(&events, 0, 1.0, Some(1), Duration::ZERO, &cancel, |event| {
            sent.push(*event);
            if *event == EventType::KeyPress(Key::KeyA) {
                Err(rdev::SimulateError)
            } else {
                Ok(())
            }
        });
        assert!(result.is_err());
        assert_eq!(sent.last(), Some(&EventType::ButtonRelease(Button::Left)));
    }

    #[test]
    fn clicks_capture_position_and_unsaved_recording_is_preserved() {
        let mut state = State::default();
        let cancel = AtomicBool::new(false);
        state.toggle_recording();
        state.on_event(
            EventType::ButtonPress(Button::Left),
            Some((42, 17)),
            &cancel,
        );
        state.toggle_recording();
        state.toggle_recording();
        assert_eq!(state.mode, Mode::Idle);
        assert_eq!(state.events.len(), 2);
        assert_eq!(
            state.events[0].event,
            EventType::MouseMove { x: 42.0, y: 17.0 }
        );
        assert_eq!(state.events[1].event, EventType::ButtonPress(Button::Left));
    }

    #[test]
    fn hotkeys_do_not_act_during_dialogs() {
        let mut state = State {
            suspend_hotkeys: true,
            ..State::default()
        };
        let cancel = AtomicBool::new(false);
        state.on_event(EventType::KeyPress(Key::F8), None, &cancel);
        assert!(!state.on_event(EventType::KeyPress(Key::F9), None, &cancel));
        assert_eq!(state.mode, Mode::Idle);
    }

    #[test]
    fn capture_records_the_next_key_combination() {
        let cancel = AtomicBool::new(false);
        let mut state = State::default();
        assert!(state.start_capture(HotkeyTarget::Record));
        state.on_event(EventType::KeyPress(Key::ControlLeft), None, &cancel);
        state.on_event(EventType::KeyPress(Key::KeyR), None, &cancel);
        let (target, hotkey) = state.take_captured().unwrap();
        assert_eq!(target, HotkeyTarget::Record);
        assert_eq!(hotkey.key, Key::KeyR);
        assert!(hotkey.modifiers.ctrl);
        assert!(state.capturing().is_none());

        state.start_capture(HotkeyTarget::Playback);
        state.on_event(EventType::KeyRelease(Key::ControlLeft), None, &cancel);
        state.on_event(EventType::KeyPress(Key::Escape), None, &cancel);
        assert!(state.capturing().is_none() && state.take_captured().is_none());
    }

    #[test]
    fn builder_capture_selects_position_key_and_cancels() {
        let cancel = AtomicBool::new(false);
        let mut state = State {
            builder_mode: true,
            ..State::default()
        };
        state.on_event(EventType::KeyPress(Key::F8), None, &cancel);
        assert_eq!(state.mode, Mode::Idle);
        state.on_event(EventType::KeyRelease(Key::F8), None, &cancel);
        state.start_builder_capture(BuilderCapture::Position(2));
        state.on_event(
            EventType::ButtonPress(Button::Right),
            Some((10, 20)),
            &cancel,
        );
        assert!(state.builder_capturing());
        state.on_event(
            EventType::ButtonPress(Button::Left),
            Some((-10, 20)),
            &cancel,
        );
        assert_eq!(
            state.take_builder_captured(),
            Some(BuilderCaptured::Position(2, -10, 20))
        );
        state.start_builder_capture(BuilderCapture::Key(1));
        state.on_event(EventType::KeyPress(Key::ShiftLeft), None, &cancel);
        state.on_event(EventType::KeyPress(Key::KeyA), None, &cancel);
        let Some(BuilderCaptured::Key(1, key)) = state.take_builder_captured() else {
            panic!("key not captured")
        };
        assert_eq!(key.key, Key::KeyA);
        assert!(key.modifiers.shift);
        state.on_event(EventType::KeyRelease(Key::ShiftLeft), None, &cancel);
        state.start_builder_capture(BuilderCapture::Position(0));
        state.on_event(EventType::KeyPress(Key::Escape), None, &cancel);
        assert_eq!(
            state.take_builder_captured(),
            Some(BuilderCaptured::Cancelled)
        );
    }

    #[test]
    fn trailing_wait_occurs_after_events_and_is_cancellable() {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_thread = cancel.clone();
        let events = vec![TimedEvent {
            at_ms: 0,
            event: EventType::KeyPress(Key::KeyA),
        }];
        let start = Instant::now();
        let mut sent = Vec::new();
        let result = play(
            &events,
            2_000,
            1.0,
            Some(1),
            Duration::ZERO,
            &cancel,
            |event| {
                sent.push((*event, start.elapsed()));
                if sent.len() == 1 {
                    let cancel_thread = cancel_thread.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(40));
                        cancel_thread.store(true, Ordering::SeqCst);
                    });
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(!result);
        assert_eq!(sent[0].0, EventType::KeyPress(Key::KeyA));
        assert!(
            sent[0].1 < Duration::from_secs(1),
            "first event must precede the trailing wait"
        );
        assert_eq!(sent[1].0, EventType::KeyRelease(Key::KeyA));
    }

    #[test]
    fn wait_only_macro_waits_on_each_repeat() {
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        assert!(play(&[], 30, 1.0, Some(2), Duration::ZERO, &cancel, |_| Ok(())).unwrap());
        assert!(start.elapsed() >= Duration::from_millis(55));
    }
}
