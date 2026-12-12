use rdev::{Button, EventType, Key};
use serde::{Deserialize, Serialize};

use crate::{
    hotkey::{is_modifier, Hotkey},
    macro_file::TimedEvent,
};

const MAX_DURATION_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_ACTIONS: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Click { button: Button, x: i32, y: i32 },
    Key { key: Hotkey },
    Wait { ms: u64 },
    Recorded { event: EventType, delay_ms: u64 },
}

pub fn from_recording(events: &[TimedEvent]) -> Result<Vec<Action>, String> {
    if events.len() > MAX_ACTIONS {
        return Err("Recording contains too many events for the builder.".into());
    }
    let mut previous = 0;
    events
        .iter()
        .map(|event| {
            let delay_ms = event
                .at_ms
                .checked_sub(previous)
                .ok_or("Recording timestamps are not ordered.")?;
            previous = event.at_ms;
            Ok(Action::Recorded {
                event: event.event,
                delay_ms,
            })
        })
        .collect()
}

pub fn compile(actions: &[Action]) -> Result<(Vec<TimedEvent>, u64), String> {
    if actions.len() > MAX_ACTIONS {
        return Err("Macro contains too many actions.".into());
    }
    let mut events = Vec::new();
    let mut time = 0_u64;
    for action in actions {
        let mut push = |event| events.push(TimedEvent { at_ms: time, event });
        match action {
            Action::Click { button, x, y } => {
                if !matches!(button, Button::Left | Button::Right | Button::Middle) {
                    return Err("Unsupported mouse button.".into());
                }
                push(EventType::MouseMove {
                    x: *x as f64,
                    y: *y as f64,
                });
                push(EventType::ButtonPress(*button));
                time += 50;
                events.push(TimedEvent {
                    at_ms: time,
                    event: EventType::ButtonRelease(*button),
                });
            }
            Action::Key { key } => {
                if is_modifier(key.key) || matches!(key.key, Key::Unknown(_) | Key::Function) {
                    return Err("Unsupported key.".into());
                }
                let modifiers = [
                    (key.modifiers.ctrl, Key::ControlLeft),
                    (key.modifiers.alt, Key::Alt),
                    (key.modifiers.shift, Key::ShiftLeft),
                    (key.modifiers.meta, Key::MetaLeft),
                ];
                for (_, modifier) in modifiers.iter().filter(|(active, _)| *active) {
                    push(EventType::KeyPress(*modifier));
                }
                push(EventType::KeyPress(key.key));
                time += 50;
                events.push(TimedEvent {
                    at_ms: time,
                    event: EventType::KeyRelease(key.key),
                });
                for (_, modifier) in modifiers.iter().rev().filter(|(active, _)| *active) {
                    events.push(TimedEvent {
                        at_ms: time,
                        event: EventType::KeyRelease(*modifier),
                    });
                }
            }
            Action::Wait { ms } => {
                if *ms == 0 {
                    return Err("Wait must be at least 1 millisecond.".into());
                }
                time = time.checked_add(*ms).ok_or("Macro duration is too long.")?;
            }
            Action::Recorded { event, delay_ms } => {
                time = time
                    .checked_add(*delay_ms)
                    .ok_or("Macro duration is too long.")?;
                events.push(TimedEvent {
                    at_ms: time,
                    event: *event,
                });
            }
        }
        if time > MAX_DURATION_MS {
            return Err("Macro duration cannot exceed 24 hours.".into());
        }
    }
    Ok((events, time))
}

pub fn reorder<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from < items.len() && to < items.len() && from != to {
        let item = items.remove(from);
        items.insert(to, item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Modifiers;

    #[test]
    fn compiles_ordered_actions_and_trailing_wait() {
        let actions = vec![
            Action::Click {
                button: Button::Left,
                x: -40,
                y: 30,
            },
            Action::Wait { ms: 500 },
            Action::Key {
                key: Hotkey::new(
                    Key::KeyA,
                    Modifiers {
                        ctrl: true,
                        ..Default::default()
                    },
                ),
            },
            Action::Wait { ms: 250 },
        ];
        let (events, duration) = compile(&actions).unwrap();
        assert_eq!(events[0].event, EventType::MouseMove { x: -40.0, y: 30.0 });
        assert_eq!(events[2].at_ms, 50);
        assert_eq!(events[3].event, EventType::KeyPress(Key::ControlLeft));
        assert_eq!(events[4].at_ms, 550);
        assert_eq!(
            events.last().unwrap().event,
            EventType::KeyRelease(Key::ControlLeft)
        );
        assert_eq!(duration, 850);
    }

    #[test]
    fn rejects_invalid_waits_and_reorders() {
        assert!(compile(&[Action::Wait { ms: 0 }]).is_err());
        assert!(compile(&[Action::Wait { ms: u64::MAX }]).is_err());
        let mut items = vec![1, 2, 3];
        reorder(&mut items, 0, 2);
        assert_eq!(items, vec![2, 3, 1]);
        reorder(&mut items, 2, 0);
        assert_eq!(items, vec![1, 2, 3]);
    }

    #[test]
    fn recorded_events_keep_exact_order_and_timing() {
        let events = vec![
            TimedEvent {
                at_ms: 100,
                event: EventType::MouseMove { x: -12.5, y: 30.25 },
            },
            TimedEvent {
                at_ms: 100,
                event: EventType::ButtonPress(Button::Left),
            },
            TimedEvent {
                at_ms: 180,
                event: EventType::Wheel {
                    delta_x: 0,
                    delta_y: -2,
                },
            },
            TimedEvent {
                at_ms: 200,
                event: EventType::KeyPress(Key::KeyA),
            },
            TimedEvent {
                at_ms: 300,
                event: EventType::KeyRelease(Key::KeyA),
            },
            TimedEvent {
                at_ms: 301,
                event: EventType::ButtonRelease(Button::Left),
            },
        ];
        let actions = from_recording(&events).unwrap();
        let (compiled, duration) = compile(&actions).unwrap();
        assert_eq!(compiled, events);
        assert_eq!(duration, 301);
        let restored: Vec<Action> =
            serde_json::from_slice(&serde_json::to_vec(&actions).unwrap()).unwrap();
        assert_eq!(compile(&restored).unwrap().0, events);
    }
}
