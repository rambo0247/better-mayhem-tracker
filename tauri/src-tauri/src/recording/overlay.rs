//! The notice a bookmark press shows over the game: a small box in the top
//! left corner of the screen the game is on, there for a few seconds.
//!
//! It is a window of its own that never takes focus, so the game keeps the
//! keyboard and a fullscreen game stays fullscreen. Clicks pass through it.
//! The capture records the game's window alone, so the notice stays out of
//! recordings, and the window asks the OS to keep it out of any other
//! capture too. Built on the first press and kept hidden between notices.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, PhysicalPosition, Runtime, WebviewUrl, WebviewWindow};

use crate::log;

const LABEL: &str = "bookmark-notice";
/// Logical px; overlay.css lays the box out to fill it
const WIDTH: f64 = 296.0;
const HEIGHT: f64 = 60.0;
/// Logical px from the screen's top and left edges
const MARGIN: f64 = 20.0;
const SHOWN_FOR: Duration = Duration::from_millis(2800);
/// overlay.html's background, painted before the page loads
const BACKGROUND: tauri::window::Color = tauri::window::Color(0x0a, 0x10, 0x24, 255);

/// What a press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// Marked at `game_ms`; `clip` when the game's end makes a clip of it
    Saved {
        game_ms: i64,
        clip: bool,
    },
    Failed,
}

impl Notice {
    /// The page's fragment: `saved/<game ms>/<1 or 0>` or `failed`.
    fn fragment(self) -> String {
        match self {
            Notice::Saved { game_ms, clip } => format!("saved/{game_ms}/{}", u8::from(clip)),
            Notice::Failed => "failed".into(),
        }
    }
}

/// Bumped by every notice, so only the latest one's timer hides the window.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Shows `notice` over the game. Off the calling thread: building a window
/// from the main thread's own event handler can deadlock on Windows.
pub fn show<R: Runtime>(app: &AppHandle<R>, notice: Notice) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = present(&app, notice) {
            log::info(format!("The bookmark notice failed: {err}"));
        }
    });
}

fn present<R: Runtime>(app: &AppHandle<R>, notice: Notice) -> tauri::Result<()> {
    let fragment = notice.fragment();
    if let Some(window) = app.get_webview_window(LABEL) {
        window.eval(format!("window.bmtNotice({fragment:?})"))?;
        return reveal(&window);
    }
    // The first notice rides in the page's address and shows once it has
    // drawn, rather than as an empty box
    let url = WebviewUrl::App(format!("overlay.html#{fragment}").into());
    let builder = tauri::WebviewWindowBuilder::new(app, LABEL, url)
        .title(crate::PRODUCT_NAME)
        .inner_size(WIDTH, HEIGHT)
        .visible(false)
        .focused(false)
        .focusable(false)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .content_protected(true)
        .background_color(BACKGROUND)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished
                && let Err(err) = reveal(&window)
            {
                log::info(format!("Showing the bookmark notice failed: {err}"));
            }
        });
    let window = crate::security::harden(builder, app).build()?;
    window.set_ignore_cursor_events(true)?;
    #[cfg(target_os = "macos")]
    above_fullscreen(&window)?;
    Ok(())
}

/// Puts the window in the screen's top left corner, shows it without
/// focusing it, and hides it a few seconds on.
fn reveal<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    let app = window.app_handle();
    // League holds the pointer on the game's screen
    let cursor = app.cursor_position()?;
    let monitor = match app.monitor_from_point(cursor.x, cursor.y)? {
        Some(monitor) => Some(monitor),
        None => app.primary_monitor()?,
    };
    if let Some(monitor) = monitor {
        let origin = monitor.position();
        let margin = (MARGIN * monitor.scale_factor()).round() as i32;
        window.set_position(PhysicalPosition::new(origin.x + margin, origin.y + margin))?;
    }
    #[cfg(target_os = "macos")]
    {
        let shown = window.clone();
        window.run_on_main_thread(move || {
            if let Ok(ns_window) = shown.ns_window() {
                // SAFETY: the window's own NSWindow, on the main thread
                let ns_window = unsafe { &*(ns_window as *const objc2_app_kit::NSWindow) };
                ns_window.orderFrontRegardless();
            }
        })?;
    }
    // tao shows a window without activating it only on its first show, so
    // ask for that directly, and above the topmost game.
    //
    // Click-through makes the window layered, and Windows draws a layered
    // window only once it is given an opacity, which tao never does: without
    // this the notice is shown but never drawn.
    #[cfg(windows)]
    {
        let shown = window.clone();
        window.run_on_main_thread(move || {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, LWA_ALPHA, SW_SHOWNOACTIVATE,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes,
                SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_LAYERED, WS_EX_TRANSPARENT,
            };
            if let Ok(hwnd) = shown.hwnd() {
                // SAFETY: the window's own handle, on the thread that owns it
                unsafe {
                    let style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
                    let layered = (WS_EX_LAYERED | WS_EX_TRANSPARENT) as isize;
                    if style & layered != layered {
                        SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, style | layered);
                    }
                    SetLayeredWindowAttributes(hwnd.0, 0, 255, LWA_ALPHA);
                    ShowWindow(hwnd.0, SW_SHOWNOACTIVATE);
                    SetWindowPos(
                        hwnd.0,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                }
            }
        })?;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    window.show()?;

    let this = SHOWN.fetch_add(1, Ordering::SeqCst) + 1;
    let hiding = window.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(SHOWN_FOR).await;
        if SHOWN.load(Ordering::SeqCst) == this {
            let _ = hiding.hide();
        }
    });
    Ok(())
}

/// A fullscreen League game sits at the shielding level, above every
/// ordinary window and on a space of its own, so the notice goes above that
/// and onto every space.
#[cfg(target_os = "macos")]
fn above_fullscreen<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    let raised = window.clone();
    window.run_on_main_thread(move || {
        use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};
        let Ok(ns_window) = raised.ns_window() else {
            return;
        };
        // SAFETY: the window's own NSWindow, on the main thread
        let ns_window = unsafe { &*(ns_window as *const NSWindow) };
        let level = objc2_core_graphics::CGShieldingWindowLevel() as isize + 1;
        ns_window.setLevel(level);
        ns_window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
    })
}

#[cfg(test)]
mod tests {
    use super::Notice;

    #[test]
    fn the_page_reads_the_notice_from_its_fragment() {
        let saved = Notice::Saved {
            game_ms: 754_250,
            clip: true,
        };
        assert_eq!(saved.fragment(), "saved/754250/1");
        let marked = Notice::Saved {
            game_ms: 0,
            clip: false,
        };
        assert_eq!(marked.fragment(), "saved/0/0");
        assert_eq!(Notice::Failed.fragment(), "failed");
    }
}
