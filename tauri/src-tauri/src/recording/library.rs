//! The recordings and clips the app keeps, as the Recordings page, the
//! viewer and the match rows read them, and the changes they make.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::retention::{self, Kind};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingInfo {
    pub id: i64,
    pub game_id: i64,
    /// `video_ms = game_time_ms + video_offset_ms`
    pub video_offset_ms: i64,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub width: i64,
    pub height: i64,
    pub fps: i64,
    pub created_at: i64,
    /// A cover frame has been saved beside the video
    pub has_cover: bool,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipInfo {
    pub id: i64,
    pub game_id: i64,
    /// The full recording it was cut from, while that is kept
    pub recording_id: Option<i64>,
    /// Its span on the game's video clock: a clip's own time 0 is `start_ms`
    pub start_ms: i64,
    pub end_ms: i64,
    /// `auto`, `manual` or `reel`
    pub source: String,
    pub kind: String,
    pub title: String,
    pub favorite: bool,
    pub has_thumbnail: bool,
    pub size_bytes: i64,
    pub created_at: i64,
    pub video_offset_ms: i64,
}

/// A game with media, and how it went for the player when its match is stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordedGame {
    pub game_id: i64,
    pub game_creation: Option<i64>,
    pub game_duration: Option<i64>,
    pub queue_id: Option<i64>,
    pub champion_id: Option<i64>,
    pub win: Option<bool>,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub recording: Option<RecordingInfo>,
    pub clips: Vec<ClipInfo>,
}

/// How much media a game has, for the camera button on match rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MediaCount {
    pub game_id: i64,
    pub clips: i64,
    pub has_recording: bool,
}

const CLIP_COLUMNS: &str = "id, game_id, recording_id, start_ms, end_ms, source, kind, title,
    favorite, thumbnail_path IS NOT NULL, size_bytes, created_at, video_offset_ms";

fn clip(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipInfo> {
    Ok(ClipInfo {
        id: row.get(0)?,
        game_id: row.get(1)?,
        recording_id: row.get(2)?,
        start_ms: row.get(3)?,
        end_ms: row.get(4)?,
        source: row.get(5)?,
        kind: row.get(6)?,
        title: row.get(7)?,
        favorite: row.get::<_, i64>(8)? != 0,
        has_thumbnail: row.get(9)?,
        size_bytes: row.get(10)?,
        created_at: row.get(11)?,
        video_offset_ms: row.get(12)?,
    })
}

fn recording(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordingInfo> {
    Ok(RecordingInfo {
        id: row.get(0)?,
        game_id: row.get(1)?,
        video_offset_ms: row.get(2)?,
        duration_ms: row.get(3)?,
        size_bytes: row.get(4)?,
        width: row.get(5)?,
        height: row.get(6)?,
        fps: row.get(7)?,
        created_at: row.get(8)?,
        has_cover: jpeg_beside(Path::new(&row.get::<_, String>(9)?)).exists(),
        favorite: row.get::<_, i64>(10)? != 0,
    })
}

const RECORDING_COLUMNS: &str =
    "id, game_id, video_offset_ms, duration_ms, size_bytes, width, height,
    fps, created_at, path, favorite";

/// A video's cover or thumbnail: a JPEG beside it.
pub fn jpeg_beside(video: &Path) -> PathBuf {
    video.with_extension("jpg")
}

/// One game's media.
pub fn game_media(conn: &Connection, game_id: i64) -> rusqlite::Result<RecordedGame> {
    let recording = conn
        .query_row(
            &format!("SELECT {RECORDING_COLUMNS} FROM recordings WHERE game_id = ?"),
            [game_id],
            recording,
        )
        .optional()?;
    let clips = conn
        .prepare_cached(&format!(
            "SELECT {CLIP_COLUMNS} FROM clips WHERE game_id = ? ORDER BY start_ms, id"
        ))?
        .query_map([game_id], clip)?
        .collect::<rusqlite::Result<_>>()?;
    let (game_creation, game_duration, queue_id, champion_id, win, kills, deaths, assists) = conn
        .query_row(
            "SELECT g.game_creation, g.game_duration, g.queue_id, p.champion_id, p.win,
                    p.kills, p.deaths, p.assists
             FROM games g LEFT JOIN player_stats p ON p.game_id = g.game_id
             WHERE g.game_id = ?",
            [game_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, Option<i64>>(4)?.map(|w| w != 0),
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?
        .unwrap_or_default();
    Ok(RecordedGame {
        game_id,
        game_creation,
        game_duration,
        queue_id,
        champion_id,
        win,
        kills,
        deaths,
        assists,
        recording,
        clips,
    })
}

/// Every game with a recording or a clip, newest first.
pub fn recorded_games(conn: &Connection) -> rusqlite::Result<Vec<RecordedGame>> {
    let ids: Vec<i64> = conn
        .prepare(
            "SELECT m.game_id FROM (
               SELECT game_id, created_at FROM recordings
               UNION ALL SELECT game_id, created_at FROM clips
             ) m LEFT JOIN games g ON g.game_id = m.game_id
             GROUP BY m.game_id
             ORDER BY COALESCE(MAX(g.game_creation), MAX(m.created_at)) DESC",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.into_iter().map(|id| game_media(conn, id)).collect()
}

pub fn media_counts(conn: &Connection) -> rusqlite::Result<Vec<MediaCount>> {
    conn.prepare(
        "SELECT game_id, SUM(clip), MAX(full) FROM (
           SELECT game_id, 1 AS clip, 0 AS full FROM clips
           UNION ALL SELECT game_id, 0, 1 FROM recordings
         ) GROUP BY game_id",
    )?
    .query_map([], |r| {
        Ok(MediaCount {
            game_id: r.get(0)?,
            clips: r.get(1)?,
            has_recording: r.get::<_, i64>(2)? != 0,
        })
    })?
    .collect()
}

pub fn set_favorite(
    conn: &Connection,
    kind: Kind,
    id: i64,
    favorite: bool,
) -> rusqlite::Result<()> {
    let table = match kind {
        Kind::FullGame => "recordings",
        Kind::Clip => "clips",
    };
    conn.execute(
        &format!("UPDATE {table} SET favorite = ? WHERE id = ?"),
        params![favorite, id],
    )?;
    Ok(())
}

pub fn rename(conn: &Connection, clip_id: i64, title: &str) -> rusqlite::Result<()> {
    let title = title.trim();
    if !title.is_empty() {
        conn.execute(
            "UPDATE clips SET title = ? WHERE id = ?",
            params![title, clip_id],
        )?;
    }
    Ok(())
}

pub fn delete_clip(conn: &Connection, clip_id: i64) -> rusqlite::Result<()> {
    retention::delete(conn, Kind::Clip, clip_id)
}

pub fn delete_recording(conn: &Connection, game_id: i64) -> rusqlite::Result<()> {
    let id: Option<i64> = conn
        .query_row(
            "SELECT id FROM recordings WHERE game_id = ?",
            [game_id],
            |r| r.get(0),
        )
        .optional()?;
    match id {
        Some(id) => retention::delete(conn, Kind::FullGame, id),
        None => Ok(()),
    }
}

/// What a media URL names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Clip(i64),
    Recording(i64),
    Thumbnail(i64),
    /// A full game's cover, by its recording's id
    Cover(i64),
}

impl Media {
    /// `asset://media/<kind>/<id>` (WebKit) or `http://asset.localhost/media/<kind>/<id>`
    /// (WebView2): the kind rides in the host or the first path segment.
    pub fn parse(host: Option<&str>, path: &str) -> Option<Self> {
        let rest = match host {
            Some("media") => path.trim_start_matches('/'),
            _ => path.trim_start_matches('/').strip_prefix("media/")?,
        };
        let (kind, id) = rest.split_once('/')?;
        let id: i64 = id.parse().ok()?;
        match kind {
            "clip" => Some(Self::Clip(id)),
            "recording" => Some(Self::Recording(id)),
            "thumb" => Some(Self::Thumbnail(id)),
            "cover" => Some(Self::Cover(id)),
            _ => None,
        }
    }

    pub fn file(self, conn: &Connection) -> rusqlite::Result<Option<PathBuf>> {
        let (sql, id) = match self {
            Self::Clip(id) => ("SELECT path FROM clips WHERE id = ?", id),
            Self::Recording(id) => ("SELECT path FROM recordings WHERE id = ?", id),
            Self::Thumbnail(id) => ("SELECT thumbnail_path FROM clips WHERE id = ?", id),
            Self::Cover(id) => {
                return Ok(Self::Recording(id)
                    .file(conn)?
                    .map(|video| jpeg_beside(&video)));
            }
        };
        Ok(conn
            .query_row(sql, [id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
            .map(PathBuf::from))
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Thumbnail(_) | Self::Cover(_) => "image/jpeg",
            _ => "video/mp4",
        }
    }
}

/// The most one answer carries. A player asks for the rest as it plays, so a
/// full game never sits in memory whole.
pub const MAX_CHUNK: u64 = 4 * 1024 * 1024;

/// The bytes a `Range` header asks of a file of `size` bytes: `bytes=a-b`,
/// `bytes=a-` or `bytes=-n`, an open end capped at [`MAX_CHUNK`]. None
/// without a header; `Err` when it can't be satisfied.
pub fn byte_range(header: Option<&str>, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = header?.trim().strip_prefix("bytes=")?;
    let (first, last) = spec.split(',').next()?.split_once('-')?;
    let (first, last) = (first.trim(), last.trim());
    let range = match (first.parse::<u64>().ok(), last.parse::<u64>().ok()) {
        (Some(a), Some(b)) => (a, b.min(size.saturating_sub(1))),
        (Some(a), None) if last.is_empty() => (a, (a + MAX_CHUNK - 1).min(size.saturating_sub(1))),
        (None, Some(n)) if first.is_empty() && n > 0 => {
            (size.saturating_sub(n), size.saturating_sub(1))
        }
        _ => return Some(Err(())),
    };
    Some(if size == 0 || range.0 > range.1 || range.0 >= size {
        Err(())
    } else {
        Ok(range)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_urls_parse_on_both_webviews() {
        assert_eq!(
            Media::parse(Some("media"), "/clip/12"),
            Some(Media::Clip(12))
        );
        assert_eq!(
            Media::parse(Some("asset.localhost"), "/media/recording/3"),
            Some(Media::Recording(3))
        );
        assert_eq!(
            Media::parse(None, "/media/thumb/9"),
            Some(Media::Thumbnail(9))
        );
        assert_eq!(
            Media::parse(Some("media"), "/cover/4"),
            Some(Media::Cover(4))
        );
        assert_eq!(Media::parse(Some("game-data"), "/clip/1"), None);
        assert_eq!(Media::parse(Some("media"), "/clip/x"), None);
        assert_eq!(Media::parse(Some("media"), "/file/1"), None);
    }

    #[test]
    fn ranges_answer_what_players_ask() {
        assert_eq!(byte_range(None, 100), None);
        assert_eq!(byte_range(Some("bytes=0-1"), 100), Some(Ok((0, 1))));
        assert_eq!(byte_range(Some("bytes=10-"), 100), Some(Ok((10, 99))));
        assert_eq!(byte_range(Some("bytes=-20"), 100), Some(Ok((80, 99))));
        assert_eq!(byte_range(Some("bytes=90-500"), 100), Some(Ok((90, 99))));
        // An open end is capped, so a large file streams in pieces
        let big = 10 * MAX_CHUNK;
        assert_eq!(
            byte_range(Some("bytes=5-"), big),
            Some(Ok((5, 4 + MAX_CHUNK)))
        );
        assert_eq!(byte_range(Some("bytes=100-"), 100), Some(Err(())));
        assert_eq!(byte_range(Some("bytes=5-2"), 100), Some(Err(())));
        assert_eq!(byte_range(Some("items=0-1"), 100), None);
    }

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::db::migrations::RECORDING_TABLES)
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE games (game_id INTEGER PRIMARY KEY, queue_id INTEGER, game_creation INTEGER,
               game_duration INTEGER);
             CREATE TABLE player_stats (game_id INTEGER PRIMARY KEY, champion_id INTEGER, win INTEGER,
               kills INTEGER, deaths INTEGER, assists INTEGER);
             INSERT INTO games VALUES (1, 2400, 1000, 900), (2, 2400, 2000, 1200);
             INSERT INTO player_stats VALUES (1, 103, 1, 10, 2, 5), (2, 22, 0, 3, 8, 9);
             INSERT INTO recordings VALUES (1, 2, '/g/2.mp4', -5000, 60000, 99, 1920, 1080, 60, 50, 0);
             INSERT INTO clips (id, game_id, recording_id, path, start_ms, end_ms, source, kind, title,
               size_bytes, created_at) VALUES
               (1, 1, NULL, '/c/1.mp4', 0, 9000, 'auto', 'ace', 'Ace', 5, 10),
               (2, 2, 1, '/c/2.mp4', 1000, 4000, 'auto', 'pentaKill', 'Penta kill', 7, 60),
               (3, 2, 1, '/c/3.mp4', 500, 900, 'manual', 'manual', 'Mine', 1, 61);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn games_with_media_come_newest_first_with_their_match() {
        let games = recorded_games(&conn()).unwrap();
        assert_eq!(games.iter().map(|g| g.game_id).collect::<Vec<_>>(), [2, 1]);
        let newest = &games[0];
        assert_eq!(
            (newest.champion_id, newest.win, newest.kills),
            (Some(22), Some(false), Some(3))
        );
        assert_eq!(
            newest.recording.as_ref().map(|r| r.duration_ms),
            Some(60_000)
        );
        assert_eq!(
            newest.clips.iter().map(|c| c.id).collect::<Vec<_>>(),
            [3, 2]
        );
        assert!(games[1].recording.is_none());
    }

    #[test]
    fn counts_favorites_renames_and_deletes() {
        let conn = conn();
        let mut counts = media_counts(&conn).unwrap();
        counts.sort_by_key(|c| c.game_id);
        assert_eq!(
            counts,
            [
                MediaCount {
                    game_id: 1,
                    clips: 1,
                    has_recording: false
                },
                MediaCount {
                    game_id: 2,
                    clips: 2,
                    has_recording: true
                },
            ]
        );
        set_favorite(&conn, Kind::Clip, 2, true).unwrap();
        let recording = game_media(&conn, 2).unwrap().recording.unwrap();
        assert!(!recording.favorite);
        set_favorite(&conn, Kind::FullGame, recording.id, true).unwrap();
        assert!(game_media(&conn, 2).unwrap().recording.unwrap().favorite);
        rename(&conn, 2, "  The penta  ").unwrap();
        rename(&conn, 2, "   ").unwrap();
        let clip = &game_media(&conn, 2).unwrap().clips[1];
        assert!(clip.favorite);
        assert_eq!(clip.title, "The penta");
        delete_recording(&conn, 2).unwrap();
        let game = game_media(&conn, 2).unwrap();
        assert!(game.recording.is_none());
        assert!(game.clips.iter().all(|c| c.recording_id.is_none()));
        delete_clip(&conn, 3).unwrap();
        assert_eq!(game_media(&conn, 2).unwrap().clips.len(), 1);
        assert_eq!(
            Media::Clip(2).file(&conn).unwrap(),
            Some(PathBuf::from("/c/2.mp4"))
        );
        assert_eq!(Media::Thumbnail(2).file(&conn).unwrap(), None);
    }
}

/// The answer to one request for a media file: the bytes `range` asks for
/// (206), the whole file when it is small and no range was asked (200), or
/// what went wrong. HEAD answers the same headers with no body.
pub fn answer(
    file: Option<&std::path::Path>,
    content_type: &str,
    head: bool,
    range: Option<&str>,
) -> tauri::http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    use tauri::http::Response;
    let status = |code: u16| {
        Response::builder()
            .status(code)
            .body(Vec::new())
            .expect("a response")
    };
    let Some(mut opened) = file.and_then(|f| std::fs::File::open(f).ok()) else {
        return status(404);
    };
    let Ok(size) = opened.metadata().map(|m| m.len()) else {
        return status(404);
    };
    let (code, first, last) = match byte_range(range, size) {
        Some(Ok((first, last))) => (206, first, last),
        Some(Err(())) => {
            return Response::builder()
                .status(416)
                .header("Content-Range", format!("bytes */{size}"))
                .body(Vec::new())
                .expect("a response");
        }
        None if size <= MAX_CHUNK => (200, 0, size.saturating_sub(1)),
        // Too big to hand over whole: the first piece, as a player asking
        // for the start would get
        None => (206, 0, MAX_CHUNK - 1),
    };
    let length = if size == 0 { 0 } else { last - first + 1 };
    let mut body = Vec::new();
    if !head && length > 0 {
        body.resize(length as usize, 0);
        if opened.seek(SeekFrom::Start(first)).is_err() || opened.read_exact(&mut body).is_err() {
            return status(500);
        }
    }
    let mut response = Response::builder()
        .status(code)
        .header("Content-Type", content_type)
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", length.to_string())
        .header("Cache-Control", "no-store");
    if code == 206 {
        response = response.header("Content-Range", format!("bytes {first}-{last}/{size}"));
    }
    response.body(body).expect("a response")
}

#[cfg(test)]
mod answer_tests {
    use super::*;

    #[test]
    fn answers_ranges_heads_and_misses() {
        let file = std::env::temp_dir().join(format!("bmt-answer-{}.mp4", std::process::id()));
        std::fs::write(&file, (0u8..100).collect::<Vec<_>>()).unwrap();
        let part = answer(Some(&file), "video/mp4", false, Some("bytes=10-19"));
        assert_eq!(part.status(), 206);
        assert_eq!(part.body(), &(10u8..20).collect::<Vec<_>>());
        assert_eq!(part.headers()["Content-Range"], "bytes 10-19/100");
        assert_eq!(part.headers()["Accept-Ranges"], "bytes");
        let whole = answer(Some(&file), "video/mp4", false, None);
        assert_eq!((whole.status().as_u16(), whole.body().len()), (200, 100));
        let head = answer(Some(&file), "video/mp4", true, Some("bytes=0-"));
        assert_eq!((head.status().as_u16(), head.body().len()), (206, 0));
        assert_eq!(head.headers()["Content-Length"], "100");
        assert_eq!(
            answer(Some(&file), "video/mp4", false, Some("bytes=200-")).status(),
            416
        );
        assert_eq!(answer(None, "video/mp4", false, None).status(), 404);
        std::fs::remove_file(&file).ok();
    }
}
