//! Game recording: the events each game's live feed reported, and what the
//! Recording section of Settings asks of the OS.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{Builder, Manager, Runtime};
use ts_rs::TS;

use super::{CommandError, CommandResult, Ctx, Domain, whole};
use crate::Host;
use crate::db;
use crate::dialogs::OpenDialog;
use crate::js_arg::{Js, JsValue};
use crate::paths::Paths;
use crate::recording::capture::{
    Capabilities, MicDevice, PermissionState, Recorder, platform_recorder, unsupported_recorder,
};
use crate::recording::events::{self, GameEvent};
use crate::recording::permissions::{self, AskedThisRun, Grant};
use crate::recording::service::{RecordingService, RecordingStatus};
use crate::recording::settings::RecordingSettings;
use crate::recording::storage;
use crate::security::Effects;

/// The platform's recorder and what this run has asked the OS for.
pub struct Recording {
    pub recorder: Arc<dyn Recorder>,
    pub asked: AskedThisRun,
}

pub struct Hooks;
impl Domain for Hooks {
    /// The real recorder only where effects reach the OS: golden replay must
    /// never raise a permission prompt or capture a window.
    fn register<R: Runtime>(builder: Builder<R>, host: &Host) -> Builder<R> {
        let recorder = match host.effects {
            Effects::System => platform_recorder(),
            _ => unsupported_recorder(),
        };
        builder.manage(Recording {
            recorder,
            asked: AskedThisRun::default(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStorage {
    pub folder: String,
    pub used_bytes: f64,
}

fn recording<R: Runtime>(ctx: &Ctx<R>) -> CommandResult<Arc<dyn Recorder>> {
    ctx.app
        .try_state::<Recording>()
        .map(|state| state.recorder.clone())
        .ok_or_else(|| CommandError::thrown("Recording is not set up"))
}

fn grant(kind: &Js<String>) -> CommandResult<Grant> {
    match kind.value().and_then(JsValue::as_json) {
        Some(serde_json::Value::String(text)) if text == "screen" => Ok(Grant::Screen),
        Some(serde_json::Value::String(text)) if text == "microphone" => Ok(Grant::Microphone),
        _ => Err(CommandError::named(
            "TypeError",
            "kind is screen or microphone",
        )),
    }
}

fn asked<R: Runtime>(ctx: &Ctx<R>, grant: Grant) -> bool {
    ctx.app
        .try_state::<Recording>()
        .is_some_and(|state| state.asked.get(grant))
}

pub async fn get_game_events<R: Runtime>(
    ctx: Ctx<R>,
    game_id: Js<i64>,
) -> CommandResult<Vec<GameEvent>> {
    let game_id = whole(&game_id)?;
    db::run(&ctx, move |conn| events::game_events(conn, game_id)).await
}

/// What recording can do here, with each grant as Settings should word it.
pub async fn get_recording_capabilities<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Capabilities> {
    let recorder = recording(&ctx)?;
    let mut caps = ctx.blocking(move || Ok(recorder.capabilities())).await?;
    let (screen_asked, mic_asked) = (asked(&ctx, Grant::Screen), asked(&ctx, Grant::Microphone));
    let (screen, microphone) = (caps.screen, caps.microphone);
    (caps.screen, caps.microphone) = db::run(&ctx, move |conn| {
        Ok((
            permissions::observe(conn, Grant::Screen, screen, screen_asked)?,
            permissions::observe(conn, Grant::Microphone, microphone, mic_asked)?,
        ))
    })
    .await?;
    Ok(caps)
}

/// Shows the OS prompt where there is one and answers the state after.
pub async fn request_recording_permission<R: Runtime>(
    ctx: Ctx<R>,
    kind: Js<String>,
) -> CommandResult<PermissionState> {
    let grant = grant(&kind)?;
    let recorder = recording(&ctx)?;
    let raw = ctx
        .blocking(move || {
            Ok(match grant {
                Grant::Screen => recorder.request_screen_permission(),
                Grant::Microphone => recorder.request_microphone_permission(),
            })
        })
        .await?;
    let asked_now = matches!(
        raw,
        PermissionState::Denied | PermissionState::NotDetermined
    );
    if asked_now && let Some(state) = ctx.app.try_state::<Recording>() {
        state.asked.mark(grant);
    }
    db::run(&ctx, move |conn| {
        permissions::remember_asked(conn, grant)?;
        permissions::observe(conn, grant, raw, asked_now)
    })
    .await
}

/// The OS's privacy pane for the grant.
pub async fn open_permission_settings<R: Runtime>(
    ctx: Ctx<R>,
    kind: Js<String>,
) -> CommandResult<()> {
    let url = match (grant(&kind)?, cfg!(windows)) {
        (_, true) => "ms-settings:privacy-microphone",
        (Grant::Screen, false) => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        (Grant::Microphone, false) => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
    };
    ctx.app.state::<Effects>().open_settings_pane(url);
    Ok(())
}

pub async fn get_mic_devices<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Vec<MicDevice>> {
    let recorder = recording(&ctx)?;
    ctx.blocking(move || Ok(recorder.mic_devices())).await
}

fn folder_of<R: Runtime>(
    ctx: &Ctx<R>,
    settings: &RecordingSettings,
) -> CommandResult<std::path::PathBuf> {
    storage::folder(settings, &ctx.app.state::<Paths>())
        .map_err(|e| CommandError::thrown(e.to_string()))
}

pub async fn get_recording_storage<R: Runtime>(ctx: Ctx<R>) -> CommandResult<RecordingStorage> {
    let settings = db::run(&ctx, RecordingSettings::load).await?;
    let folder = folder_of(&ctx, &settings)?;
    let used = ctx
        .blocking(move || Ok((storage::usage(&folder), folder)))
        .await?;
    Ok(RecordingStorage {
        folder: used.1.display().to_string(),
        used_bytes: used.0 as f64,
    })
}

/// A folder the user picked for recordings, or none when they cancelled.
/// The page stores it.
pub async fn choose_recording_folder<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Option<String>> {
    let options = OpenDialog {
        title: "Choose where recordings are saved".into(),
        filters: Vec::new(),
        properties: vec!["openDirectory".into(), "createDirectory".into()],
    };
    let picked = super::data::dialogs(&ctx).open(&ctx.window, options).await;
    Ok(picked.map(|path| path.display().to_string()))
}

pub async fn open_recording_folder<R: Runtime>(ctx: Ctx<R>) -> CommandResult<()> {
    let settings = db::run(&ctx, RecordingSettings::load).await?;
    let folder = folder_of(&ctx, &settings)?;
    ctx.app.state::<Effects>().open_path(&folder);
    Ok(())
}

pub async fn get_recording_status<R: Runtime>(ctx: Ctx<R>) -> CommandResult<RecordingStatus> {
    Ok(ctx
        .app
        .try_state::<RecordingService>()
        .map_or(RecordingStatus::Off, |service| service.status()))
}
