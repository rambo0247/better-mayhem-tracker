//! The bookmark key, heard straight from the keyboard. A fullscreen League
//! game takes the display, and with it the keyboard, ahead of the hotkeys
//! macOS hands out, so a registered hotkey never fires in game. A listen-only
//! event tap at the HID level hears every key first. It needs Input
//! Monitoring, and only ever reads: the key still reaches the game.

use std::ffi::c_void;
use std::sync::mpsc;
use std::thread::JoinHandle;

use crate::recording::capture::PermissionState;

type CFRef = *mut c_void;
type TapCallback = extern "C" fn(CFRef, u32, CFRef, *mut c_void) -> CFRef;

const HID_EVENT_TAP: u32 = 0;
const HEAD_INSERT: u32 = 0;
const LISTEN_ONLY: u32 = 1;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;
/// Shift, Control, Option and Command. A bookmark is the bare key; the
/// function-key flag every F key carries is left out.
const CHORD_FLAGS: u64 = 0x0002_0000 | 0x0004_0000 | 0x0008_0000 | 0x0010_0000;
/// `kIOHIDRequestTypeListenEvent`
const LISTEN_EVENT: u32 = 1;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: TapCallback,
        user_info: *mut c_void,
    ) -> CFRef;
    fn CGEventTapEnable(tap: CFRef, enable: bool);
    fn CGEventGetIntegerValueField(event: CFRef, field: u32) -> i64;
    fn CGEventGetFlags(event: CFRef) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFRef;
    fn CFMachPortCreateRunLoopSource(allocator: CFRef, port: CFRef, order: isize) -> CFRef;
    fn CFMachPortInvalidate(port: CFRef);
    fn CFRunLoopGetCurrent() -> CFRef;
    fn CFRunLoopAddSource(run_loop: CFRef, source: CFRef, mode: CFRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(run_loop: CFRef);
    fn CFRelease(object: CFRef);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
    fn IOHIDRequestAccess(request: u32) -> bool;
}

/// Input Monitoring for this process, as the OS answers it.
pub fn access() -> PermissionState {
    // SAFETY: a plain status read
    match unsafe { IOHIDCheckAccess(LISTEN_EVENT) } {
        0 => PermissionState::Granted,
        1 => PermissionState::Denied,
        _ => PermissionState::NotDetermined,
    }
}

/// Shows the prompt the first time; System Settings after that.
pub fn request_access() -> PermissionState {
    // SAFETY: the OS shows its own prompt
    unsafe { IOHIDRequestAccess(LISTEN_EVENT) };
    access()
}

/// The virtual key code of F1 to F12 by name.
pub fn keycode(key: &str) -> Option<u16> {
    Some(match key {
        "F1" => 0x7A,
        "F2" => 0x78,
        "F3" => 0x63,
        "F4" => 0x76,
        "F5" => 0x60,
        "F6" => 0x61,
        "F7" => 0x62,
        "F8" => 0x64,
        "F9" => 0x65,
        "F10" => 0x6D,
        "F11" => 0x67,
        "F12" => 0x6F,
        _ => return None,
    })
}

/// Whether a key-down is the bookmark: the key alone, pressed, not held.
fn is_press(keycode: i64, autorepeat: i64, flags: u64, wanted: u16) -> bool {
    keycode == i64::from(wanted) && autorepeat == 0 && flags & CHORD_FLAGS == 0
}

/// The key's state across events. A HID-level tap sees the repeats of a held
/// key as plain key-downs, so a press counts only after the key came up.
#[derive(Default)]
struct Held(bool);

impl Held {
    /// A key-down of the bookmark key: whether it is a new press.
    fn down(&mut self) -> bool {
        !std::mem::replace(&mut self.0, true)
    }

    fn up(&mut self) {
        self.0 = false;
    }
}

struct Listener {
    keycode: u16,
    on_press: Box<dyn Fn() + Send>,
    tap: CFRef,
    held: std::sync::Mutex<Held>,
}

extern "C" fn on_event(_proxy: CFRef, kind: u32, event: CFRef, user: *mut c_void) -> CFRef {
    // SAFETY: `user` is the Listener the tap thread owns for the tap's life
    let listener = unsafe { &*(user as *const Listener) };
    match kind {
        // A slow callback or secure input switches the tap off; turn it back on
        TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER_INPUT => {
            // SAFETY: the tap is live while its thread runs
            unsafe { CGEventTapEnable(listener.tap, true) };
        }
        KEY_DOWN => {
            // SAFETY: plain reads of the event the tap hands over
            let (code, repeat, flags) = unsafe {
                (
                    CGEventGetIntegerValueField(event, FIELD_KEYCODE),
                    CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT),
                    CGEventGetFlags(event),
                )
            };
            let mut held = listener.held.lock().expect("held lock");
            if is_press(code, repeat, flags, listener.keycode) && held.down() {
                drop(held);
                (listener.on_press)();
            }
        }
        KEY_UP => {
            // SAFETY: a plain read of the event the tap hands over
            let code = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) };
            if code == i64::from(listener.keycode) {
                listener.held.lock().expect("held lock").up();
            }
        }
        _ => {}
    }
    event
}

/// A running tap. Dropping it stops the tap and its thread.
pub struct KeyTap {
    run_loop: usize,
    thread: Option<JoinHandle<()>>,
}

impl KeyTap {
    /// Listens for `keycode` on a thread of its own. None without Input
    /// Monitoring, or when the OS refuses the tap.
    pub fn start(keycode: u16, on_press: Box<dyn Fn() + Send>) -> Option<Self> {
        // Never let creating the tap be what asks: Settings asks, on purpose
        if access() != PermissionState::Granted {
            return None;
        }
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("bmt-bookmark-key".into())
            .spawn(move || {
                let mut listener = Box::new(Listener {
                    keycode,
                    on_press,
                    tap: std::ptr::null_mut(),
                    held: std::sync::Mutex::default(),
                });
                let user = &mut *listener as *mut Listener as *mut c_void;
                // SAFETY: the callback and `user` outlive the tap, which this
                // thread invalidates before `listener` drops
                let tap = unsafe {
                    CGEventTapCreate(
                        HID_EVENT_TAP,
                        HEAD_INSERT,
                        LISTEN_ONLY,
                        (1 << KEY_DOWN) | (1 << KEY_UP),
                        on_event,
                        user,
                    )
                };
                if tap.is_null() {
                    let _ = ready.send(None);
                    return;
                }
                listener.tap = tap;
                // SAFETY: CoreFoundation calls on objects made here, on this thread
                unsafe {
                    let source = CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0);
                    let run_loop = CFRunLoopGetCurrent();
                    CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes);
                    CGEventTapEnable(tap, true);
                    let _ = ready.send(Some(run_loop as usize));
                    CFRunLoopRun();
                    CGEventTapEnable(tap, false);
                    CFMachPortInvalidate(tap);
                    CFRelease(source);
                    CFRelease(tap);
                }
                drop(listener);
            })
            .ok()?;
        match started.recv() {
            Ok(Some(run_loop)) => Some(Self {
                run_loop,
                thread: Some(thread),
            }),
            _ => {
                thread.join().ok();
                None
            }
        }
    }
}

impl Drop for KeyTap {
    fn drop(&mut self) {
        // SAFETY: the run loop lives until its thread returns, which is joined below
        unsafe { CFRunLoopStop(self.run_loop as CFRef) };
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_key_has_a_code() {
        for n in 1..=12 {
            assert!(keycode(&format!("F{n}")).is_some(), "F{n}");
        }
        assert_eq!(keycode("F9"), Some(0x65));
        assert_eq!(keycode("KeyA"), None);
    }

    #[test]
    fn a_bookmark_is_the_bare_key_pressed_once() {
        const FN: u64 = 0x0080_0000;
        assert!(is_press(0x65, 0, 0, 0x65));
        // F keys carry the function flag
        assert!(is_press(0x65, 0, FN, 0x65));
        // Held down: only the first press counts
        assert!(!is_press(0x65, 1, 0, 0x65));
        // A chord with F9 is something else
        assert!(!is_press(0x65, 0, 0x0010_0000, 0x65));
        assert!(!is_press(0x64, 0, 0, 0x65));
    }

    /// Holding the key sends repeats that look like presses at this level;
    /// only a key-down after a key-up starts a new one.
    #[test]
    fn a_held_key_bookmarks_once() {
        let mut held = Held::default();
        assert!(held.down());
        assert!(!held.down(), "a repeat while held");
        assert!(!held.down());
        held.up();
        assert!(held.down(), "the next press");
    }

    /// Without Input Monitoring the OS refuses the tap, and says so.
    #[test]
    fn a_tap_starts_only_with_input_monitoring() {
        let tap = KeyTap::start(0x65, Box::new(|| {}));
        assert_eq!(tap.is_some(), access() == PermissionState::Granted);
    }
}
