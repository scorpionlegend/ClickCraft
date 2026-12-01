#![allow(clippy::upper_case_acronyms)]
#[cfg(feature = "unstable_grab")]
use crate::macos::keyboard::Keyboard;
use crate::rdev::{Button, Event, EventType};
use cocoa::base::id;
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, EventField};
#[cfg(feature = "unstable_grab")]
use lazy_static::lazy_static;
use std::convert::TryInto;
use std::os::raw::c_void;
#[cfg(feature = "unstable_grab")]
use std::sync::Mutex;
use std::time::SystemTime;

use crate::macos::keycodes::key_from_code;

pub type CFMachPortRef = *const c_void;
pub type CFIndex = u64;
pub type CFAllocatorRef = id;
pub type CFRunLoopSourceRef = id;
pub type CFRunLoopRef = id;
pub type CFRunLoopMode = id;
pub type CGEventTapProxy = id;
pub type CGEventRef = CGEvent;

// https://developer.apple.com/documentation/coregraphics/cgeventtapplacement?language=objc
pub type CGEventTapPlacement = u32;
#[allow(non_upper_case_globals)]
pub const kCGHeadInsertEventTap: u32 = 0;

// https://developer.apple.com/documentation/coregraphics/cgeventtapoptions?language=objc
#[allow(non_upper_case_globals)]
#[repr(u32)]
pub enum CGEventTapOption {
    #[cfg(feature = "unstable_grab")]
    Default = 0,
    ListenOnly = 1,
}

pub static mut LAST_FLAGS: CGEventFlags = CGEventFlags::CGEventFlagNull;
#[cfg(feature = "unstable_grab")]
lazy_static! {
    pub static ref KEYBOARD_STATE: Mutex<Keyboard> = Mutex::new(Keyboard::new().unwrap());
}

// https://developer.apple.com/documentation/coregraphics/cgeventmask?language=objc
pub type CGEventMask = u64;
#[allow(non_upper_case_globals)]
pub const kCGEventMaskForAllEvents: u64 = (1 << CGEventType::LeftMouseDown as u64)
    + (1 << CGEventType::LeftMouseUp as u64)
    + (1 << CGEventType::RightMouseDown as u64)
    + (1 << CGEventType::RightMouseUp as u64)
    + (1 << CGEventType::MouseMoved as u64)
    + (1 << CGEventType::LeftMouseDragged as u64)
    + (1 << CGEventType::RightMouseDragged as u64)
    + (1 << CGEventType::KeyDown as u64)
    + (1 << CGEventType::KeyUp as u64)
    + (1 << CGEventType::FlagsChanged as u64)
    + (1 << CGEventType::ScrollWheel as u64);

#[cfg(target_os = "macos")]
#[link(name = "Cocoa", kind = "framework")]
extern "C" {
    #[allow(improper_ctypes)]
    pub fn CGEventTapCreate(
        tap: CGEventTapLocation,
        place: CGEventTapPlacement,
        options: CGEventTapOption,
        eventsOfInterest: CGEventMask,
        callback: QCallback,
        user_info: id,
    ) -> CFMachPortRef;
    pub fn CFMachPortCreateRunLoopSource(
        allocator: CFAllocatorRef,
        tap: CFMachPortRef,
        order: CFIndex,
    ) -> CFRunLoopSourceRef;
    pub fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFRunLoopMode);
    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    pub fn CFRunLoopRun();

    pub static kCFRunLoopCommonModes: CFRunLoopMode;

}
pub type QCallback = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    _type: CGEventType,
    cg_event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

pub unsafe fn convert_without_name(_type: CGEventType, cg_event: &CGEvent) -> Option<Event> {
    convert(_type, cg_event, |_, _| None)
}

pub unsafe fn convert(
    _type: CGEventType,
    cg_event: &CGEvent,
    translate: impl FnOnce(u32, CGEventFlags) -> Option<String>,
) -> Option<Event> {
    let option_type = match _type {
        CGEventType::LeftMouseDown => Some(EventType::ButtonPress(Button::Left)),
        CGEventType::LeftMouseUp => Some(EventType::ButtonRelease(Button::Left)),
        CGEventType::RightMouseDown => Some(EventType::ButtonPress(Button::Right)),
        CGEventType::RightMouseUp => Some(EventType::ButtonRelease(Button::Right)),
        CGEventType::MouseMoved => {
            let point = cg_event.location();
            Some(EventType::MouseMove {
                x: point.x,
                y: point.y,
            })
        }
        CGEventType::KeyDown => {
            let code = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            Some(EventType::KeyPress(key_from_code(code.try_into().ok()?)))
        }
        CGEventType::KeyUp => {
            let code = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            Some(EventType::KeyRelease(key_from_code(code.try_into().ok()?)))
        }
        CGEventType::FlagsChanged => {
            let code = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            let code = code.try_into().ok()?;
            let flags = cg_event.get_flags();
            if flags < LAST_FLAGS {
                LAST_FLAGS = flags;
                Some(EventType::KeyRelease(key_from_code(code)))
            } else {
                LAST_FLAGS = flags;
                Some(EventType::KeyPress(key_from_code(code)))
            }
        }
        CGEventType::ScrollWheel => {
            let delta_y =
                cg_event.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1);
            let delta_x =
                cg_event.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2);
            Some(EventType::Wheel { delta_x, delta_y })
        }
        _ => None,
    };
    if let Some(event_type) = option_type {
        let name = match event_type {
            EventType::KeyPress(_) => {
                let code =
                    cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u32;
                let flags = cg_event.get_flags();
                translate(code, flags)
            }
            _ => None,
        };
        return Some(Event {
            event_type,
            time: SystemTime::now(),
            name,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rdev::Key;
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    fn key_event(code: u16, down: bool) -> CGEvent {
        let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        CGEvent::new_keyboard_event(source, code, down).unwrap()
    }

    #[test]
    fn physical_events_do_not_require_text_translation() {
        std::thread::spawn(|| unsafe {
            for (code, key) in [(0, Key::KeyA), (100, Key::F8), (101, Key::F9)] {
                for (down, event_type, expected) in [
                    (true, CGEventType::KeyDown, EventType::KeyPress(key)),
                    (false, CGEventType::KeyUp, EventType::KeyRelease(key)),
                ] {
                    let event = convert_without_name(event_type, &key_event(code, down)).unwrap();
                    assert_eq!(event.event_type, expected);
                    assert_eq!(event.name, None);
                }
            }
            LAST_FLAGS = CGEventFlags::CGEventFlagNull;
            let shift = key_event(56, true);
            shift.set_flags(CGEventFlags::CGEventFlagShift);
            assert_eq!(
                convert_without_name(CGEventType::FlagsChanged, &shift)
                    .unwrap()
                    .event_type,
                EventType::KeyPress(Key::ShiftLeft)
            );
            shift.set_flags(CGEventFlags::CGEventFlagNull);
            assert_eq!(
                convert_without_name(CGEventType::FlagsChanged, &shift)
                    .unwrap()
                    .event_type,
                EventType::KeyRelease(Key::ShiftLeft)
            );
            assert_eq!(
                convert_without_name(CGEventType::LeftMouseDown, &shift)
                    .unwrap()
                    .event_type,
                EventType::ButtonPress(Button::Left)
            );
            let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
            let scroll = CGEvent::new_scroll_event(
                source,
                core_graphics::event::ScrollEventUnit::PIXEL,
                2,
                12,
                -3,
                0,
            )
            .unwrap();
            assert_eq!(
                convert_without_name(CGEventType::ScrollWheel, &scroll)
                    .unwrap()
                    .event_type,
                EventType::Wheel {
                    delta_x: -3,
                    delta_y: 12
                }
            );
        })
        .join()
        .unwrap();
    }
}
