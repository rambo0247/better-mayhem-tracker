//! What a captured game leaves behind. The capture's fragmented file is
//! planned into clips from the game's events, each cut by remux with no
//! re-encode, kept whole as a seekable file if the settings say so, and
//! then deleted. A sidecar beside each capture in progress holds what the
//! end needs, so a capture a crash cut short is finished at the next start.

use std::io;
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::events::game_events;
use super::media;
use super::plan::plan_clips;
use super::settings::RecordingSettings;
use crate::db::Database;

/// What a capture records beside its `.partial.mp4`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sidecar {
    pub game_id: i64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// None until a poll of the game has lined its clock up with the video's
    pub offset_ms: Option<i64>,
}

pub fn partial_path(folder: &Path, game_id: i64) -> PathBuf {
    folder.join("games").join(format!("{game_id}.partial.mp4"))
}

fn sidecar_path(partial: &Path) -> PathBuf {
    partial.with_extension("json")
}

pub fn write_sidecar(partial: &Path, sidecar: &Sidecar) -> io::Result<()> {
    let json = serde_json::to_vec(sidecar).map_err(io::Error::other)?;
    let tmp = sidecar_path(partial).with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(tmp, sidecar_path(partial))
}

fn read_sidecar(partial: &Path) -> Option<Sidecar> {
    serde_json::from_slice(&std::fs::read(sidecar_path(partial)).ok()?).ok()
}

/// What finishing a game kept.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Finished {
    pub full_game: bool,
    pub clips: usize,
}

fn db_err(e: crate::commands::CommandError) -> io::Error {
    io::Error::other(e.message)
}

/// Finishes the capture at `partial`: plans and cuts its clips, keeps the
/// full game when asked, records both, and removes the capture. Running it
/// twice on the same files is harmless: rows are keyed by game and span.
pub fn finish_game(
    db: &Database,
    settings: &RecordingSettings,
    folder: &Path,
    partial: &Path,
    sidecar: &Sidecar,
    now_ms: i64,
) -> io::Result<Finished> {
    let movie = media::read(partial)?;
    let duration_ms = media::duration_ms(&movie);
    let game_id = sidecar.game_id;
    let offset_ms = sidecar.offset_ms.unwrap_or(0);
    let mut finished = Finished::default();

    let mut recording_id = None;
    if settings.keep.full_game() {
        let path = folder.join("games").join(format!("{game_id}.mp4"));
        let size = media::write(&path, &movie)?;
        recording_id = Some(
            db.with(|conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO recordings
                       (game_id, path, video_offset_ms, duration_ms, size_bytes, width,
                        height, fps, created_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        game_id,
                        path.display().to_string(),
                        offset_ms,
                        duration_ms as i64,
                        size as i64,
                        sidecar.width,
                        sidecar.height,
                        sidecar.fps,
                        now_ms
                    ],
                )?;
                conn.query_row(
                    "SELECT id FROM recordings WHERE game_id = ?",
                    [game_id],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map_err(db_err)?,
        );
        finished.full_game = true;
    }

    if settings.keep.clips() {
        let events = db.with(|conn| game_events(conn, game_id)).map_err(db_err)?;
        let clips_dir = folder.join("clips");
        std::fs::create_dir_all(&clips_dir)?;
        for window in plan_clips(&events, settings, offset_ms, duration_ms) {
            let Some((clip, start_ms)) = media::cut(&movie, window.start_ms, window.end_ms) else {
                continue;
            };
            let end_ms = start_ms + media::duration_ms(&clip);
            let path = clips_dir.join(format!("{game_id}-{start_ms}.mp4"));
            let size = media::write(&path, &clip)?;
            db.with(|conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO clips
                       (game_id, recording_id, path, start_ms, end_ms, source, kind, title,
                        favorite, size_bytes, created_at, video_offset_ms)
                     VALUES (?, ?, ?, ?, ?, 'auto', ?, ?, 0, ?, ?, ?)",
                    params![
                        game_id,
                        recording_id,
                        path.display().to_string(),
                        start_ms as i64,
                        end_ms as i64,
                        window.kind,
                        window.title,
                        size as i64,
                        now_ms,
                        offset_ms
                    ],
                )
            })
            .map_err(db_err)?;
            finished.clips += 1;
        }
    }

    std::fs::remove_file(partial).ok();
    std::fs::remove_file(sidecar_path(partial)).ok();
    Ok(finished)
}

/// Removes a capture that can't be saved, with its sidecar.
pub fn discard(partial: &Path) {
    std::fs::remove_file(partial).ok();
    std::fs::remove_file(sidecar_path(partial)).ok();
}

/// Captures a crash or a force-quit left unfinished under `folder`, with
/// what each one's sidecar knows (its game id from the file name otherwise).
pub fn leftover_captures(folder: &Path) -> Vec<(PathBuf, Sidecar)> {
    let Ok(entries) = std::fs::read_dir(folder.join("games")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            let game_id: i64 = name.strip_suffix(".partial.mp4")?.parse().ok()?;
            let sidecar = read_sidecar(&path).unwrap_or(Sidecar {
                game_id,
                width: 0,
                height: 0,
                fps: 0,
                offset_ms: None,
            });
            Some((path, sidecar))
        })
        .collect()
}
