use std::fmt;

use rdev::Key;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Modifiers {
    pub fn from_keys<'a>(keys: impl IntoIterator<Item = &'a Key>) -> Self {
        let mut modifiers = Self::default();
        for key in keys {
            match key {
                Key::ControlLeft | Key::ControlRight => modifiers.ctrl = true,
                Key::Alt | Key::AltGr => modifiers.alt = true,
                Key::ShiftLeft | Key::ShiftRight => modifiers.shift = true,
                Key::MetaLeft | Key::MetaRight => modifiers.meta = true,
                _ => {}
            }
        }
        modifiers
    }

    pub fn is_empty(self) -> bool {
        self == Self::default()
    }
}

pub fn is_modifier(key: Key) -> bool {
    matches!(
        key,
        Key::ControlLeft
            | Key::ControlRight
            | Key::Alt
            | Key::AltGr
            | Key::ShiftLeft
            | Key::ShiftRight
            | Key::MetaLeft
            | Key::MetaRight
    )
}

impl fmt::Display for Modifiers {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (alt, meta) = if cfg!(target_os = "macos") {
            ("Option", "Cmd")
        } else if cfg!(target_os = "windows") {
            ("Alt", "Win")
        } else {
            ("Alt", "Super")
        };
        for (active, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, alt),
            (self.shift, "Shift"),
            (self.meta, meta),
        ] {
            if active {
                write!(formatter, "{name}+")?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "HotkeyRepr")]
pub struct Hotkey {
    pub key: Key,
    pub modifiers: Modifiers,
}

// Settings written before combinations were supported stored just the key.
#[derive(Deserialize)]
#[serde(untagged)]
enum HotkeyRepr {
    Full {
        key: Key,
        #[serde(default)]
        modifiers: Modifiers,
    },
    Legacy(Key),
}

impl From<HotkeyRepr> for Hotkey {
    fn from(repr: HotkeyRepr) -> Self {
        match repr {
            HotkeyRepr::Full { key, modifiers } => Self { key, modifiers },
            HotkeyRepr::Legacy(key) => Self::new(key, Modifiers::default()),
        }
    }
}

impl Hotkey {
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    pub fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        self.key == key && self.modifiers == modifiers
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if is_modifier(self.key) {
            return Err("Choose a key together with any modifiers, not only a modifier.");
        }
        if matches!(self.key, Key::Unknown(_) | Key::Function) {
            return Err("That key is not supported as a hotkey.");
        }
        if self.modifiers.is_empty() && !can_be_used_alone(self.key) {
            return Err("Add Ctrl, Alt, Shift, or the system key so normal typing does not trigger the hotkey.");
        }
        Ok(())
    }
}

// Keys that are not used for typing text may be hotkeys without a modifier.
fn can_be_used_alone(key: Key) -> bool {
    matches!(
        key,
        Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
            | Key::PrintScreen
            | Key::ScrollLock
            | Key::Pause
            | Key::Insert
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    )
}

fn key_label(key: Key) -> String {
    let name = format!("{key:?}");
    if let Some(letter) = name.strip_prefix("Key").filter(|rest| rest.len() == 1) {
        return letter.to_owned();
    }
    if let Some(digit) = name.strip_prefix("Num").filter(|rest| rest.len() == 1) {
        return digit.to_owned();
    }
    if let Some(rest) = name.strip_prefix("Kp") {
        return format!("Numpad {rest}");
    }
    match key {
        Key::UpArrow => "Up".into(),
        Key::DownArrow => "Down".into(),
        Key::LeftArrow => "Left".into(),
        Key::RightArrow => "Right".into(),
        Key::BackQuote => "`".into(),
        Key::Minus => "-".into(),
        Key::Equal => "=".into(),
        Key::LeftBracket => "[".into(),
        Key::RightBracket => "]".into(),
        Key::SemiColon => ";".into(),
        Key::Quote => "'".into(),
        Key::BackSlash | Key::IntlBackslash => "\\".into(),
        Key::Comma => ",".into(),
        Key::Dot => ".".into(),
        Key::Slash => "/".into(),
        _ => name,
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}{}", self.modifiers, key_label(self.key))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyTarget {
    Record,
    Playback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub record: Hotkey,
    pub playback: Hotkey,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            record: Hotkey::new(Key::F8, Modifiers::default()),
            playback: Hotkey::new(Key::F9, Modifiers::default()),
        }
    }
}

impl Hotkeys {
    pub fn get(&self, target: HotkeyTarget) -> Hotkey {
        match target {
            HotkeyTarget::Record => self.record,
            HotkeyTarget::Playback => self.playback,
        }
    }

    pub fn with(mut self, target: HotkeyTarget, hotkey: Hotkey) -> Self {
        match target {
            HotkeyTarget::Record => self.record = hotkey,
            HotkeyTarget::Playback => self.playback = hotkey,
        }
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        self.record.validate()?;
        self.playback.validate()?;
        if self.record == self.playback {
            return Err("Recording and playback hotkeys must be different.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_full_settings_deserialize() {
        let legacy: Hotkeys = serde_json::from_str(r#"{"record":"F6","playback":"F7"}"#).unwrap();
        assert_eq!(legacy.record, Hotkey::new(Key::F6, Modifiers::default()));

        let hotkeys = Hotkeys::default().with(
            HotkeyTarget::Record,
            Hotkey::new(
                Key::KeyR,
                Modifiers {
                    ctrl: true,
                    shift: true,
                    ..Modifiers::default()
                },
            ),
        );
        let restored: Hotkeys =
            serde_json::from_str(&serde_json::to_string(&hotkeys).unwrap()).unwrap();
        assert_eq!(restored, hotkeys);
    }

    #[test]
    fn typing_keys_need_a_modifier_and_modifiers_alone_are_rejected() {
        assert!(Hotkey::new(Key::KeyR, Modifiers::default())
            .validate()
            .is_err());
        assert!(Hotkey::new(Key::ControlLeft, Modifiers::default())
            .validate()
            .is_err());
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert!(Hotkey::new(Key::KeyR, ctrl).validate().is_ok());
        assert!(Hotkey::new(Key::F8, Modifiers::default())
            .validate()
            .is_ok());
    }

    #[test]
    fn hotkeys_are_labelled_for_display() {
        let modifiers = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            Hotkey::new(Key::KeyR, modifiers).to_string(),
            "Ctrl+Shift+R"
        );
        assert_eq!(Hotkey::new(Key::F8, Modifiers::default()).to_string(), "F8");
    }
}
