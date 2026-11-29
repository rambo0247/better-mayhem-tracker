//! The bookmark hotkey. Pressed during a game, it marks that moment in the
//! game's event log, where the end-of-game planner clips it and the viewer
//! shows it. Registered only while Settings has it on.

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use super::editing;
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

/// Registers the hotkey the settings name, or none when it's off.
pub fn apply<R: Runtime>(app: &AppHandle<R>, settings: &RecordingSettings) {
    let shortcuts = app.global_shortcut();
    if let Err(err) = shortcuts.unregister_all() {
        log::info(format!("Clearing the bookmark hotkey failed: {err}"));
    }
    if !settings.bookmark_hotkey {
        return;
    }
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

fn bookmark<R: Runtime>(app: &AppHandle<R>) {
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
    match editing::add_bookmark(&db, game_id, game_ms) {
        Ok(_) => log::info(format!("Bookmarked game {game_id} at {} s", game_ms / 1000)),
        Err(err) => log::info(format!("Saving the bookmark failed: {err}")),
    }
}
