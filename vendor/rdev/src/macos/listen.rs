#![allow(improper_ctypes_definitions)]
use crate::macos::common::*;
use crate::rdev::{Event, ListenError};
use cocoa::base::nil;
use cocoa::foundation::NSAutoreleasePool;
use core_graphics::event::{CGEventTapLocation, CGEventType};
use std::os::raw::c_void;

static mut GLOBAL_CALLBACK: Option<Box<dyn FnMut(Event)>> = None;

#[link(name = "Cocoa", kind = "framework")]
extern "C" {}

unsafe extern "C" fn raw_callback(
    _proxy: CGEventTapProxy,
    _type: CGEventType,
    cg_event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    // println!("Event ref {:?}", cg_event_ptr);
    // let cg_event: CGEvent = transmute_copy::<*mut c_void, CGEvent>(&cg_event_ptr);
    // ClickCraft records physical keys, so avoid background-thread text translation.
    if let Some(event) = convert_without_name(_type, &cg_event) {
        if let Some(callback) = &mut GLOBAL_CALLBACK {
            callback(event);
        }
    }
    // println!("Event ref END {:?}", cg_event_ptr);
    // cg_event_ptr
    cg_event
}

pub fn listen<T>(callback: T) -> Result<(), ListenError>
where
    T: FnMut(Event) + 'static,
{
    unsafe {
        GLOBAL_CALLBACK = Some(Box::new(callback));
        let _pool = NSAutoreleasePool::new(nil);
        let tap = CGEventTapCreate(
            CGEventTapLocation::HID, // HID, Session, AnnotatedSession,
            kCGHeadInsertEventTap,
            CGEventTapOption::ListenOnly,
            kCGEventMaskForAllEvents,
            raw_callback,
            nil,
        );
        if tap.is_null() {
            return Err(ListenError::EventTapError);
        }
        let _loop = CFMachPortCreateRunLoopSource(nil, tap, 0);
        if _loop.is_null() {
            return Err(ListenError::LoopSourceError);
        }

        let current_loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(current_loop, _loop, kCFRunLoopCommonModes);

        CGEventTapEnable(tap, true);
        CFRunLoopRun();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rdev::{EventType, Key};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    use std::sync::{Arc, Mutex};

    #[test]
    fn physical_key_reaches_listener_without_text() {
        let received = Arc::new(Mutex::new(Vec::new()));
        let captured = received.clone();
        std::thread::spawn(move || unsafe {
            GLOBAL_CALLBACK = Some(Box::new(move |event| {
                captured.lock().unwrap().push((event.event_type, event.name));
            }));
            let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
            let event = core_graphics::event::CGEvent::new_keyboard_event(source, 0, true).unwrap();
            raw_callback(nil, CGEventType::KeyDown, event, std::ptr::null_mut());
            GLOBAL_CALLBACK = None;
        })
        .join()
        .unwrap();
        assert_eq!(
            *received.lock().unwrap(),
            vec![(EventType::KeyPress(Key::KeyA), None)]
        );
    }
}
