//! The bookmark hotkey. Pressed during a game, it marks that moment in the
//! game's event log, where the end-of-game planner clips it and the viewer
//! shows it, and says so over the game ([`super::overlay`]). Registered only
//! while Settings has it on.
//!
//! On macOS a fullscreen game keeps registered hotkeys from firing, so with
//! Input Monitoring allowed the key is heard from the keyboard instead
//! ([`super::macos::keys`]); without it, the registered hotkey still works
//! while the game is windowed or not in front.

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use super::bookmark_key::BookmarkKey;
use super::editing;
use super::overlay::{self, Notice};
use super::service::RecordingService;
use super::settings::RecordingSettings;
use crate::db::Database;
use crate::log;

pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                bookmark(app);
            }
        })
        .build()
}

#[cfg(target_os = "macos")]
static KEY_TAP: std::sync::Mutex<Option<super::macos::keys::KeyTap>> = std::sync::Mutex::new(None);

/// Whether the key is heard straight from the keyboard.
pub fn listening() -> bool {
    #[cfg(target_os = "macos")]
    return KEY_TAP.lock().expect("key tap lock").is_some();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Listens for the key the settings name, or for none when it's off.
pub fn apply<R: Runtime>(app: &AppHandle<R>, settings: &RecordingSettings) {
    let shortcuts = app.global_shortcut();
    if let Err(err) = shortcuts.unregister_all() {
        log::info(format!("Clearing the bookmark hotkey failed: {err}"));
    }
    #[cfg(target_os = "macos")]
    KEY_TAP.lock().expect("key tap lock").take();
    if !settings.bookmark_hotkey {
        return;
    }
    let Some(key) = BookmarkKey::parse(&settings.hotkey) else {
        log::info(format!("{} is not a bookmark key", settings.hotkey));
        return;
    };
    #[cfg(target_os = "macos")]
    if let Some(code) = key.mac_keycode() {
        use super::macos::keys::{KeyTap, chord_flags};
        let handle = app.clone();
        let flags = chord_flags(key.modifiers);
        let tap = KeyTap::start(code, flags, Box::new(move || bookmark(&handle)));
        if let Some(tap) = tap {
            *KEY_TAP.lock().expect("key tap lock") = Some(tap);
            log::info(format!(
                "The bookmark key {} works in fullscreen games",
                settings.hotkey
            ));
            return;
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = key;
    match settings.hotkey.parse::<Shortcut>() {
        Ok(shortcut) => {
            if let Err(err) = shortcuts.register(shortcut) {
                log::info(format!(
                    "The bookmark hotkey {} is taken: {err}",
                    settings.hotkey
                ));
            }
        }
        Err(err) => log::info(format!("{} is not a hotkey: {err}", settings.hotkey)),
    }
}

/// Presses closer together than this are one bookmark: a double tap, or a
/// held key's repeat
const BOOKMARK_GAP: std::time::Duration = std::time::Duration::from_millis(1500);

static LAST_BOOKMARK: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Whether a press now starts a new bookmark, and remembers it if so.
fn new_bookmark(last: &mut Option<std::time::Instant>, now: std::time::Instant) -> bool {
    if last.is_some_and(|at| now.duration_since(at) < BOOKMARK_GAP) {
        return false;
    }
    *last = Some(now);
    true
}

fn bookmark<R: Runtime>(app: &AppHandle<R>) {
    if !new_bookmark(
        &mut LAST_BOOKMARK.lock().expect("bookmark lock"),
        std::time::Instant::now(),
    ) {
        return;
    }
    let Some(service) = app.try_state::<RecordingService>() else {
        return;
    };
    let Some((game_id, game_ms)) = service.game_clock() else {
        log::info("Bookmark pressed outside a game");
        return;
    };
    let Some(db) = app.try_state::<Database>() else {
        return;
    };
    let notice = match editing::add_bookmark(&db, game_id, game_ms) {
        Ok(_) => {
            log::info(format!("Bookmarked game {game_id} at {} s", game_ms / 1000));
            // Whether the game's end clips it, as the planner will decide
            let clip = db
                .with(RecordingSettings::load)
                .is_ok_and(|s| s.enabled && s.keep.clips() && s.clip_events.bookmarks);
            Notice::Saved { game_ms, clip }
        }
        Err(err) => {
            log::info(format!("Saving the bookmark failed: {err}"));
            Notice::Failed
        }
    };
    overlay::show(app, notice);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::new_bookmark;

    #[test]
    fn presses_within_a_moment_make_one_bookmark() {
        let mut last = None;
        let t0 = Instant::now();
        assert!(new_bookmark(&mut last, t0));
        assert!(!new_bookmark(&mut last, t0 + Duration::from_millis(500)));
        assert!(!new_bookmark(&mut last, t0 + Duration::from_millis(1400)));
        assert!(new_bookmark(&mut last, t0 + Duration::from_millis(1600)));
        assert!(!new_bookmark(&mut last, t0 + Duration::from_millis(2000)));
    }
}
