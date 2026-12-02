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
    AudioDevice, Capabilities, PermissionState, Recorder, platform_recorder, unsupported_recorder,
};
use crate::recording::editing;
use crate::recording::events::{self, GameEvent};
use crate::recording::library::{self, Media, MediaCount, RecordedGame};
use crate::recording::permissions::{self, AskedThisRun, Grant};
use crate::recording::retention::Kind;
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
        Some(serde_json::Value::String(text)) if text == "keyboard" => Ok(Grant::Keyboard),
        _ => Err(CommandError::named(
            "TypeError",
            "kind is screen, microphone or keyboard",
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
    let asked_now = [Grant::Screen, Grant::Microphone, Grant::Keyboard].map(|g| asked(&ctx, g));
    let raw = (caps.screen, caps.microphone, caps.keyboard);
    (caps.screen, caps.microphone, caps.keyboard) = db::run(&ctx, move |conn| {
        Ok((
            permissions::observe(conn, Grant::Screen, raw.0, asked_now[0])?,
            permissions::observe(conn, Grant::Microphone, raw.1, asked_now[1])?,
            permissions::observe(conn, Grant::Keyboard, raw.2, asked_now[2])?,
        ))
    })
    .await?;
    if caps.keyboard == PermissionState::Granted {
        listen_for_bookmarks(&ctx).await?;
    }
    Ok(caps)
}

/// Shows the OS prompt where there is one and answers the state after.
pub async fn request_recording_permission<R: Runtime>(
    ctx: Ctx<R>,
    kind: Js<String>,
) -> CommandResult<PermissionState> {
    let grant = grant(&kind)?;
    let recorder = recording(&ctx)?;
    let asked_before = asked(&ctx, grant);
    let now = {
        let recorder = recorder.clone();
        ctx.blocking(move || Ok(recorder.capabilities())).await?
    };
    let now = match grant {
        Grant::Screen => now.screen,
        Grant::Microphone => now.microphone,
        Grant::Keyboard => now.keyboard,
    };
    let lost = db::run(&ctx, move |conn| {
        permissions::observe(conn, grant, now, asked_before)
    })
    .await?
        == PermissionState::Lost;
    let raw = ctx
        .blocking(move || {
            if lost {
                recorder.forget_grant(grant);
            }
            Ok(match grant {
                Grant::Screen => recorder.request_screen_permission(),
                Grant::Microphone => recorder.request_microphone_permission(),
                Grant::Keyboard => recorder.request_keyboard_permission(),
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
    let state = db::run(&ctx, move |conn| {
        permissions::remember_asked(conn, grant)?;
        permissions::observe(conn, grant, raw, asked_now)
    })
    .await?;
    if grant == Grant::Keyboard && raw == PermissionState::Granted {
        listen_for_bookmarks(&ctx).await?;
    }
    Ok(state)
}

/// Moves the bookmark key onto the keyboard listener once Input Monitoring
/// is allowed, which takes effect without a restart.
async fn listen_for_bookmarks<R: Runtime>(ctx: &Ctx<R>) -> CommandResult<()> {
    if crate::recording::hotkey::listening() {
        return Ok(());
    }
    let settings = db::run(ctx, RecordingSettings::load).await?;
    crate::recording::hotkey::apply(&ctx.app, &settings);
    Ok(())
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
        (Grant::Keyboard, false) => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        }
    };
    ctx.app.state::<Effects>().open_settings_pane(url);
    Ok(())
}

pub async fn get_mic_devices<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Vec<AudioDevice>> {
    let recorder = recording(&ctx)?;
    ctx.blocking(move || Ok(recorder.mic_devices())).await
}

/// Output devices desktop audio can be taken from (Windows); empty on macOS,
/// which records the whole system mix.
pub async fn get_output_devices<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Vec<AudioDevice>> {
    let recorder = recording(&ctx)?;
    ctx.blocking(move || Ok(recorder.output_devices())).await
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

pub async fn get_recorded_games<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Vec<RecordedGame>> {
    db::run(&ctx, library::recorded_games).await
}

pub async fn get_game_media<R: Runtime>(
    ctx: Ctx<R>,
    game_id: Js<i64>,
) -> CommandResult<RecordedGame> {
    let game_id = whole(&game_id)?;
    db::run(&ctx, move |conn| library::game_media(conn, game_id)).await
}

pub async fn get_media_counts<R: Runtime>(ctx: Ctx<R>) -> CommandResult<Vec<MediaCount>> {
    db::run(&ctx, library::media_counts).await
}

fn text(value: &Js<String>) -> String {
    match value.value().and_then(JsValue::as_json) {
        Some(serde_json::Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

pub async fn set_clip_favorite<R: Runtime>(
    ctx: Ctx<R>,
    clip_id: Js<i64>,
    favorite: Js<bool>,
) -> CommandResult<()> {
    let (clip_id, favorite) = (whole(&clip_id)?, favorite.typed().unwrap_or(false));
    db::run(&ctx, move |conn| {
        library::set_favorite(conn, Kind::Clip, clip_id, favorite)
    })
    .await
}

pub async fn set_recording_favorite<R: Runtime>(
    ctx: Ctx<R>,
    recording_id: Js<i64>,
    favorite: Js<bool>,
) -> CommandResult<()> {
    let (recording_id, favorite) = (whole(&recording_id)?, favorite.typed().unwrap_or(false));
    db::run(&ctx, move |conn| {
        library::set_favorite(conn, Kind::FullGame, recording_id, favorite)
    })
    .await
}

pub async fn rename_clip<R: Runtime>(
    ctx: Ctx<R>,
    clip_id: Js<i64>,
    title: Js<String>,
) -> CommandResult<()> {
    let (clip_id, title) = (whole(&clip_id)?, text(&title));
    db::run(&ctx, move |conn| library::rename(conn, clip_id, &title)).await
}

pub async fn delete_clip<R: Runtime>(ctx: Ctx<R>, clip_id: Js<i64>) -> CommandResult<()> {
    let clip_id = whole(&clip_id)?;
    db::run(&ctx, move |conn| library::delete_clip(conn, clip_id)).await
}

pub async fn delete_recording<R: Runtime>(ctx: Ctx<R>, game_id: Js<i64>) -> CommandResult<()> {
    let game_id = whole(&game_id)?;
    db::run(&ctx, move |conn| library::delete_recording(conn, game_id)).await
}

/// Shows a clip's or a full game's file in Finder or Explorer.
pub async fn reveal_media<R: Runtime>(
    ctx: Ctx<R>,
    kind: Js<String>,
    id: Js<i64>,
) -> CommandResult<()> {
    let id = whole(&id)?;
    let media = match text(&kind).as_str() {
        "clip" => Media::Clip(id),
        "recording" => Media::Recording(id),
        _ => {
            return Err(CommandError::named(
                "TypeError",
                "kind is clip or recording",
            ));
        }
    };
    if let Some(file) = db::run(&ctx, move |conn| media.file(conn)).await? {
        ctx.app.state::<Effects>().reveal(&file);
    }
    Ok(())
}

/// Keeps a frame the page drew as a clip's thumbnail or a full game's cover:
/// a base64 JPEG, written beside the video.
pub async fn save_thumbnail<R: Runtime>(
    ctx: Ctx<R>,
    kind: Js<String>,
    id: Js<i64>,
    jpeg_base64: Js<String>,
) -> CommandResult<()> {
    use base64::Engine;
    let id = whole(&id)?;
    let clip = match text(&kind).as_str() {
        "clip" => true,
        "recording" => false,
        _ => {
            return Err(CommandError::named(
                "TypeError",
                "kind is clip or recording",
            ));
        }
    };
    let encoded = text(&jpeg_base64);
    let encoded = encoded.rsplit(',').next().unwrap_or_default().to_owned();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| CommandError::thrown(format!("not a base64 image: {e}")))?;
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return Err(CommandError::thrown("not a JPEG"));
    }
    db::run(&ctx, move |conn| {
        let video = if clip {
            Media::Clip(id)
        } else {
            Media::Recording(id)
        };
        let Some(video) = video.file(conn)? else {
            return Ok(());
        };
        let image = library::jpeg_beside(&video);
        if std::fs::write(&image, &bytes).is_ok() && clip {
            conn.execute(
                "UPDATE clips SET thumbnail_path = ? WHERE id = ?",
                rusqlite::params![image.display().to_string(), id],
            )?;
        }
        Ok(())
    })
    .await
}

/// Cuts `start_ms..end_ms` of a game's full recording into a manual clip
/// and answers its id.
pub async fn create_clip<R: Runtime>(
    ctx: Ctx<R>,
    game_id: Js<i64>,
    start_ms: Js<i64>,
    end_ms: Js<i64>,
) -> CommandResult<i64> {
    let (game_id, start, end) = (whole(&game_id)?, whole(&start_ms)?, whole(&end_ms)?);
    let now = ctx.now_ms()?;
    let settings = db::run(&ctx, RecordingSettings::load).await?;
    let folder = folder_of(&ctx, &settings)?;
    let app = ctx.app.clone();
    let id = ctx
        .blocking(move || {
            let db = app.state::<crate::db::Database>();
            editing::create_manual_clip(
                &db,
                &folder,
                game_id,
                start.max(0) as u64,
                end.max(0) as u64,
                now,
            )
            .map_err(|e| CommandError::thrown(e.to_string()))
        })
        .await?;
    crate::events::recording_ready(&ctx.app, &game_id);
    Ok(id)
}

/// Joins a game's clips into its highlight reel and answers the reel's id.
pub async fn create_highlight<R: Runtime>(ctx: Ctx<R>, game_id: Js<i64>) -> CommandResult<i64> {
    let game_id = whole(&game_id)?;
    let now = ctx.now_ms()?;
    let settings = db::run(&ctx, RecordingSettings::load).await?;
    let folder = folder_of(&ctx, &settings)?;
    let app = ctx.app.clone();
    let id = ctx
        .blocking(move || {
            let db = app.state::<crate::db::Database>();
            editing::create_reel(&db, &folder, game_id, now)
                .map_err(|e| CommandError::thrown(e.to_string()))
        })
        .await?;
    crate::events::recording_ready(&ctx.app, &game_id);
    Ok(id)
}
