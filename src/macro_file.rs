use rdev::EventType;
use serde::{Deserialize, Serialize};

use crate::{
    builder::{self, Action},
    hotkey::{is_modifier, Hotkeys, Modifiers},
};

const FORMAT_VERSION: u32 = 1;
const MAX_EVENTS: usize = 1_000_000;
const MAX_DURATION_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimedEvent {
    pub at_ms: u64,
    pub event: EventType,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacroFile {
    pub version: u32,
    pub events: Vec<TimedEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<Action>>,
}

impl MacroFile {
    pub fn new(events: Vec<TimedEvent>) -> Self {
        Self {
            version: FORMAT_VERSION,
            events,
            actions: None,
        }
    }

    pub fn validate_with_hotkeys(&self, hotkeys: Hotkeys) -> Result<(), String> {
        if self.version != FORMAT_VERSION {
            return Err(format!("Unsupported macro version: {}", self.version));
        }
        if self.events.len() > MAX_EVENTS {
            return Err("Macro contains too many events.".into());
        }
        if let Some(actions) = &self.actions {
            if builder::compile(actions)?.0 != self.events {
                return Err("Builder actions do not match macro events.".into());
            }
        }
        let mut previous = 0;
        let mut held = std::collections::HashSet::new();
        for event in &self.events {
            if event.at_ms < previous || event.at_ms > MAX_DURATION_MS {
                return Err("Macro timestamps must be ordered and within 24 hours.".into());
            }
            match event.event {
                EventType::KeyPress(key) if is_modifier(key) => {
                    held.insert(key);
                }
                EventType::KeyRelease(key) if is_modifier(key) => {
                    held.remove(&key);
                }
                EventType::KeyPress(key) | EventType::KeyRelease(key)
                    if [hotkeys.record, hotkeys.playback].iter().any(|hotkey| {
                        hotkey.key == key
                            && (matches!(event.event, EventType::KeyRelease(_))
                                || hotkey.modifiers == Modifiers::from_keys(held.iter()))
                    }) =>
                {
                    return Err(
                        "The configured hotkeys are reserved for ClickCraft controls.".into(),
                    );
                }
                EventType::MouseMove { x, y } if !x.is_finite() || !y.is_finite() => {
                    return Err("Macro contains an invalid mouse position.".into());
                }
                EventType::Wheel { delta_x, delta_y }
                    if delta_x.unsigned_abs() > 1000 || delta_y.unsigned_abs() > 1000 =>
                {
                    return Err("Macro contains an excessive scroll event.".into());
                }
                _ => {}
            }
            previous = event.at_ms;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rdev::Key;

    #[test]
    fn macro_round_trip_preserves_events() {
        let original = MacroFile::new(vec![
            TimedEvent {
                at_ms: 20,
                event: EventType::MouseMove { x: 10.0, y: 30.0 },
            },
            TimedEvent {
                at_ms: 50,
                event: EventType::KeyPress(Key::KeyA),
            },
            TimedEvent {
                at_ms: 80,
                event: EventType::KeyRelease(Key::KeyA),
            },
        ]);
        let json = serde_json::to_string(&original).unwrap();
        let restored: MacroFile = serde_json::from_str(&json).unwrap();
        restored.validate_with_hotkeys(Hotkeys::default()).unwrap();
        assert_eq!(restored.events[1].event, EventType::KeyPress(Key::KeyA));
        assert_eq!(restored.events[2].at_ms, 80);
    }

    #[test]
    fn rejects_invalid_macros() {
        let cases = [
            MacroFile {
                version: 2,
                events: vec![],
                actions: None,
            },
            MacroFile::new(vec![
                TimedEvent {
                    at_ms: 10,
                    event: EventType::KeyPress(Key::KeyA),
                },
                TimedEvent {
                    at_ms: 9,
                    event: EventType::KeyRelease(Key::KeyA),
                },
            ]),
            MacroFile::new(vec![TimedEvent {
                at_ms: 0,
                event: EventType::KeyPress(Key::F8),
            }]),
            MacroFile::new(vec![TimedEvent {
                at_ms: 0,
                event: EventType::MouseMove {
                    x: f64::NAN,
                    y: 0.0,
                },
            }]),
            MacroFile::new(vec![TimedEvent {
                at_ms: 0,
                event: EventType::Wheel {
                    delta_x: i64::MIN,
                    delta_y: 0,
                },
            }]),
        ];
        for case in cases {
            assert!(case.validate_with_hotkeys(Hotkeys::default()).is_err());
        }
    }

    #[test]
    fn rejects_configured_hotkeys_in_macros() {
        let file = MacroFile::new(vec![TimedEvent {
            at_ms: 0,
            event: EventType::KeyPress(Key::F6),
        }]);
        let hotkeys = Hotkeys {
            record: crate::hotkey::Hotkey::new(Key::F6, Modifiers::default()),
            playback: crate::hotkey::Hotkey::new(Key::F7, Modifiers::default()),
        };
        assert!(file.validate_with_hotkeys(hotkeys).is_err());
        assert!(file.validate_with_hotkeys(Hotkeys::default()).is_ok());
    }

    #[test]
    fn builder_actions_round_trip_and_must_match_events() {
        let actions = vec![
            Action::Click {
                button: rdev::Button::Left,
                x: -12,
                y: 34,
            },
            Action::Wait { ms: 500 },
            Action::Key {
                key: crate::hotkey::Hotkey::new(Key::Return, Modifiers::default()),
            },
            Action::Wait { ms: 250 },
        ];
        let mut file = MacroFile::new(builder::compile(&actions).unwrap().0);
        file.actions = Some(actions.clone());
        let mut restored: MacroFile =
            serde_json::from_slice(&serde_json::to_vec(&file).unwrap()).unwrap();
        restored.validate_with_hotkeys(Hotkeys::default()).unwrap();
        assert_eq!(restored.actions, Some(actions));
        restored.events.remove(0);
        assert!(restored.validate_with_hotkeys(Hotkeys::default()).is_err());
    }
}
