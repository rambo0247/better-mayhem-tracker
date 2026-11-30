//! The recording service inside the app: its env over the app handle, and
//! starting it beside the live tracker.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use tauri::{AppHandle, Manager, Runtime};
use tokio::sync::broadcast;

use super::service::{RecordingEnv, RecordingService, RecordingStatus};
use super::settings::RecordingSettings;
use super::storage;
use crate::commands::Clock;
use crate::commands::recording::Recording;
use crate::db::Database;
use crate::lcu::LcuStatus;
use crate::paths::Paths;

struct AppRecording<R: Runtime>(AppHandle<R>);

impl<R: Runtime> RecordingEnv for AppRecording<R> {
    fn settings(&self) -> RecordingSettings {
        self.db()
            .and_then(|db| db.with(RecordingSettings::load).ok())
            .unwrap_or_default()
    }

    fn folder(&self, settings: &RecordingSettings) -> io::Result<PathBuf> {
        storage::folder(settings, &self.0.state::<Paths>())
    }

    fn db(&self) -> Option<&Database> {
        self.0.try_state::<Database>().map(|state| state.inner())
    }

    fn now_ms(&self) -> i64 {
        self.0
            .try_state::<Clock>()
            .map_or(Clock::System, |clock| *clock)
            .now_ms()
    }

    fn live_game_id(&self) -> Option<i64> {
        let sync = self.0.try_state::<crate::lcu::sync::LcuSync>()?;
        // Called from the recording thread, so asking the client may block
        let id = sync.lcu.live_game_ref_or_fetch()?.game_id;
        (id > 0.0 && id.fract() == 0.0).then_some(id as i64)
    }

    fn status_changed(&self, status: &RecordingStatus) {
        crate::events::recording_status(&self.0, status);
    }

    fn game_saved(&self, game_id: i64) {
        crate::events::recording_ready(&self.0, &game_id);
    }
}

/// Starts recording games, following the client's `changes` from its status
/// now. The real app only; golden replay never records.
pub fn start<R: Runtime>(app: &AppHandle<R>, mut changes: broadcast::Receiver<LcuStatus>) {
    let Some(recording) = app.try_state::<Recording>() else {
        return;
    };
    let env = AppRecording(app.clone());
    super::hotkey::apply(app, &env.settings());
    let service = RecordingService::start(recording.recorder.clone(), Arc::new(env));
    if let Some(sync) = app.try_state::<crate::lcu::sync::LcuSync>() {
        service.client_status(sync.lcu.status());
    }
    app.manage(service.clone());
    tauri::async_runtime::spawn(async move {
        loop {
            match changes.recv().await {
                Ok(status) => service.client_status(status),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}
