//! The bookmark key, heard straight from the keyboard. A game in front can
//! keep the hotkeys other apps register from firing (raw input's
//! `RIDEV_NOHOTKEYS` does), and with League in front a registered key fired
//! only once the player alt-tabbed out. A low-level keyboard hook hears every
//! key before any app does, and only listens, so the key still reaches the
//! game and chat.
//!
//! Keys are matched by scan code, the physical key Settings recorded, so the
//! number pad's keys match with Num Lock off too, when Windows reports them
//! as the arrows and the navigation block.

use std::sync::Mutex;
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG,
    PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::recording::bookmark_key::{EXTENDED, Modifiers};

/// The key the hook listens for, and where its presses go. One hook at a
/// time: the hook procedure has no other way to reach it.
struct Wanted {
    scan: u16,
    modifiers: Modifiers,
    /// Down since its last key-up: a held key repeats key-downs
    held: bool,
    presses: mpsc::Sender<()>,
}

static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);

/// The scan code of a key event, extended keys marked with [`EXTENDED`].
/// Software that sends a virtual key with no scan code gets the code its
/// virtual key has on this layout.
fn event_scan(scan_code: u32, flags: u32, vk: u32, scan_of_vk: impl Fn(u32) -> u32) -> u16 {
    if scan_code == 0 {
        // MAPVK_VK_TO_VSC_EX puts 0xE0 in the high byte for an extended key
        let mapped = scan_of_vk(vk);
        let extended = if mapped & 0xFF00 == 0xE000 {
            EXTENDED
        } else {
            0
        };
        return extended | (mapped & 0xFF) as u16;
    }
    let extended = if flags & LLKHF_EXTENDED != 0 {
        EXTENDED
    } else {
        0
    };
    extended | (scan_code & 0xFF) as u16
}

/// Whether a key-down with `held` modifiers down (and the Windows key, `win`)
/// is the bookmark: exactly its modifiers, and not a chord with the Windows key.
fn chord_matches(held: Modifiers, win: bool, wanted: Modifiers) -> bool {
    !win && held == wanted
}

fn down(vk: u16) -> bool {
    // SAFETY: a plain read of the key's state
    unsafe { GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam is the event's KBDLLHOOKSTRUCT
        let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let scan = event_scan(event.scanCode, event.flags, event.vkCode, |vk| {
            // SAFETY: a plain lookup in the keyboard layout
            unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) }
        });
        // try_lock: the hook must never wait, or Windows drops it
        if let Ok(mut wanted) = WANTED.try_lock()
            && let Some(wanted) = wanted.as_mut()
            && wanted.scan == scan
        {
            match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let first = !std::mem::replace(&mut wanted.held, true);
                    let held = Modifiers {
                        ctrl: down(VK_CONTROL),
                        alt: down(VK_MENU),
                        shift: down(VK_SHIFT),
                    };
                    let win = down(VK_LWIN) || down(VK_RWIN);
                    if first && chord_matches(held, win, wanted.modifiers) {
                        let _ = wanted.presses.send(());
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => wanted.held = false,
                _ => {}
            }
        }
    }
    // SAFETY: passes the event on unchanged; the hook only listens
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// A running hook. Dropping it removes the hook and stops its threads.
pub struct KeyHook {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl KeyHook {
    /// Listens for the key with scan code `scan` (from
    /// [`crate::recording::bookmark_key::BookmarkKey::windows_scan`]) held
    /// with exactly `modifiers`. None when Windows refuses the hook.
    pub fn start(scan: u16, modifiers: Modifiers, on_press: Box<dyn Fn() + Send>) -> Option<Self> {
        let (presses, pressed) = mpsc::channel::<()>();
        // Presses are handled on a thread of their own: the hook returns at
        // once, and saving a bookmark writes to the database
        std::thread::Builder::new()
            .name("bmt-bookmark-press".into())
            .spawn(move || {
                for () in pressed {
                    on_press();
                }
            })
            .ok()?;
        *WANTED.lock().expect("wanted lock") = Some(Wanted {
            scan,
            modifiers,
            held: false,
            presses,
        });
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("bmt-bookmark-key".into())
            .spawn(move || {
                // SAFETY: the hook is installed, served and removed on this
                // thread, which runs the message loop a low-level hook needs
                unsafe {
                    let module = GetModuleHandleW(std::ptr::null());
                    let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0);
                    if hook.is_null() {
                        let _ = ready.send(None);
                        return;
                    }
                    let _ = ready.send(Some(GetCurrentThreadId()));
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
                    UnhookWindowsHookEx(hook);
                }
            });
        let started = thread.ok().map(|thread| (started.recv(), thread));
        match started {
            Some((Ok(Some(thread_id)), thread)) => Some(Self {
                thread_id,
                thread: Some(thread),
            }),
            Some((_, thread)) => {
                thread.join().ok();
                WANTED.lock().expect("wanted lock").take();
                None
            }
            None => {
                WANTED.lock().expect("wanted lock").take();
                None
            }
        }
    }
}

impl Drop for KeyHook {
    fn drop(&mut self) {
        // SAFETY: ends the hook thread's message loop; the thread is joined below
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        // Closes the press channel, which ends the press thread
        WANTED.lock().expect("wanted lock").take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers {
        ctrl: false,
        alt: false,
        shift: false,
    };

    #[test]
    fn a_key_is_its_scan_code_with_the_extended_flag() {
        let never = |_| panic!("no lookup for a key with a scan code");
        // The number pad's 2, Num Lock on or off, and the down arrow
        assert_eq!(event_scan(0x50, 0, 0x62, never), 0x50);
        assert_eq!(event_scan(0x50, 0, 0x28, never), 0x50);
        assert_eq!(
            event_scan(0x50, LLKHF_EXTENDED, 0x28, never),
            EXTENDED | 0x50
        );
        assert_eq!(event_scan(0x24, 0, u32::from(b'J'), never), 0x24);
    }

    #[test]
    fn a_key_sent_without_a_scan_code_takes_its_virtual_keys() {
        assert_eq!(event_scan(0, 0, u32::from(b'J'), |_| 0x24), 0x24);
        assert_eq!(event_scan(0, 0, 0x28, |_| 0xE050), EXTENDED | 0x50);
    }

    #[test]
    fn a_bookmark_is_its_key_with_exactly_its_modifiers() {
        let ctrl = Modifiers { ctrl: true, ..NONE };
        assert!(chord_matches(NONE, false, NONE));
        assert!(chord_matches(ctrl, false, ctrl));
        assert!(!chord_matches(ctrl, false, NONE));
        assert!(!chord_matches(NONE, false, ctrl));
        assert!(!chord_matches(NONE, true, NONE), "a Windows key chord");
    }

    /// The key it listens for is set while the hook runs and cleared with it,
    /// so a stopped hook leaves nothing for the next one.
    #[test]
    fn a_hook_leaves_nothing_behind() {
        let hook = KeyHook::start(0x76, NONE, Box::new(|| {}));
        assert_eq!(WANTED.lock().unwrap().is_some(), hook.is_some());
        drop(hook);
        assert!(WANTED.lock().unwrap().is_none());
    }
}
