//! The settings the page may read and write, and whether autostart is
//! offered. Ported by T11 and T23.

use tauri::{Manager, Runtime};

use rusqlite::params;

use super::{CommandResult, Ctx, Domain};
use crate::autostart::{self, LoginItems};
use crate::db::js::Cell;
use crate::db::{self, js, settings};
use crate::js_arg::{Js, JsValue};

pub struct Hooks;
impl Domain for Hooks {}

/// `RENDERER_SETTINGS.has(key)`: a Set holds strings only, so any other value
/// is not a renderer setting.
fn renderer_key(key: &Js<String>) -> Option<&str> {
    match key.value().and_then(JsValue::as_json) {
        Some(serde_json::Value::String(key)) if settings::is_renderer_setting(key) => Some(key),
        _ => None,
    }
}

/// The stored value as Electron hands it to the page, a blob or a number
/// included, which the page's own comparisons then reject.
pub async fn get_setting<R: Runtime>(ctx: Ctx<R>, key: Js<String>) -> CommandResult<Cell> {
    let Some(key) = renderer_key(&key) else {
        return Ok(Cell::Null);
    };
    let key = key.to_owned();
    db::run(&ctx, move |conn| settings::get_setting(conn, &key)).await
}

pub async fn is_auto_start_supported<R: Runtime>(_ctx: Ctx<R>) -> CommandResult<bool> {
    Ok(autostart::is_supported())
}

pub async fn set_setting<R: Runtime>(
    ctx: Ctx<R>,
    key: Js<String>,
    value: Js<String>,
) -> CommandResult<()> {
    let Some(key) = renderer_key(&key) else {
        eprintln!("Refused to write non-renderer setting: {}", js_text(&key));
        return Ok(());
    };
    let key = key.to_owned();
    let recording = key == crate::recording::settings::RECORDING_SETTING;
    // better-sqlite3 binds the value as the page sent it
    db::run(&ctx, move |conn| {
        conn.prepare_cached("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")?
            .execute(params![key, js::bind_js(value.value())?])?;
        // The one setting with a home outside the database: the login item
        // is rewritten to match, on `value === "true"`
        if key == "auto_start" {
            let enabled = matches!(
                value.value().and_then(JsValue::as_json),
                Some(serde_json::Value::String(text)) if text == "true"
            );
            let target = autostart::registered_target();
            autostart::apply(conn, &LoginItems::System, target.as_deref(), enabled)?;
        }
        Ok(())
    })
    .await?;
    if recording {
        trim_recordings(&ctx).await?;
    }
    if recording
        && let Some(service) = ctx
            .app
            .try_state::<crate::recording::service::RecordingService>()
    {
        service.settings_changed();
        let settings = db::run(&ctx, crate::recording::settings::RecordingSettings::load).await?;
        crate::recording::hotkey::apply(&ctx.app, &settings);
    }
    Ok(())
}

/// Deletes what the recording limits now pick, before the page reads the
/// storage again, so a lowered limit applies on saving instead of at the
/// next game.
async fn trim_recordings<R: Runtime>(ctx: &Ctx<R>) -> CommandResult<()> {
    use crate::recording::{retention, settings::RecordingSettings};
    let now = ctx.now_ms()?;
    let gone = db::run(ctx, move |conn| {
        let settings = RecordingSettings::load(conn)?;
        retention::trim(conn, settings.retention_limits(), now)
    })
    .await?;
    if !gone.is_empty() {
        crate::log::info(format!(
            "The new recording limits deleted {} recording(s) or clip(s)",
            gone.len()
        ));
    }
    Ok(())
}

/// How `console.warn` prints the refused key.
fn js_text(key: &Js<String>) -> String {
    match key.value() {
        None => "undefined".to_owned(),
        Some(JsValue::NonFinite(n)) => js::number_to_string(*n),
        Some(JsValue::Json(serde_json::Value::String(text))) => text.clone(),
        Some(JsValue::Json(other)) => other.to_string(),
    }
}
