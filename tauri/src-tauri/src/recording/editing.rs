//! Clips the player makes in the viewer: a span of the full recording cut
//! by hand, and a game's highlight reel, every clip of it joined back to
//! back. Both are remuxes of the app's own files, so no frame is re-encoded.

use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::events::GameEvent;
use super::media;
use crate::db::Database;

fn db_err(e: crate::commands::CommandError) -> io::Error {
    io::Error::other(e.message)
}

/// `m:ss` of a game time, to the nearest second.
fn clock(game_ms: i64) -> String {
    let s = (game_ms.max(0) + 500) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Cuts `start_ms..end_ms` of a game's full recording into a `manual` clip
/// and answers its id. The cut opens on the keyframe at or before the start.
pub fn create_manual_clip(
    db: &Database,
    folder: &Path,
    game_id: i64,
    start_ms: u64,
    end_ms: u64,
    now_ms: i64,
) -> io::Result<i64> {
    let (recording_id, path, offset_ms): (i64, String, i64) = db
        .with(|conn| {
            conn.query_row(
                "SELECT id, path, video_offset_ms FROM recordings WHERE game_id = ?",
                [game_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
        })
        .map_err(db_err)?
        .ok_or_else(|| io::Error::other("this game's full recording isn't kept"))?;
    if end_ms <= start_ms {
        return Err(io::Error::other("the clip ends before it starts"));
    }
    let movie = media::read(Path::new(&path))?;
    let (clip, start) = media::cut(&movie, start_ms, end_ms)
        .ok_or_else(|| io::Error::other("that span is outside the recording"))?;
    let end = start + media::duration_ms(&clip);
    let file = folder
        .join("clips")
        .join(format!("{game_id}-m{start}-{end}.mp4"));
    std::fs::create_dir_all(folder.join("clips"))?;
    let size = media::write(&file, &clip)?;
    let title = format!("Clip at {}", clock(start as i64 - offset_ms));
    insert(
        db,
        game_id,
        Some(recording_id),
        &file,
        (start, end),
        ("manual", "manual", &title),
        size,
        now_ms,
        offset_ms,
    )
}

/// Joins every clip of a game, in game order, into its one `reel`, replacing
/// an earlier reel, and answers its id.
pub fn create_reel(db: &Database, folder: &Path, game_id: i64, now_ms: i64) -> io::Result<i64> {
    let clips: Vec<(String, i64)> = db
        .with(|conn| {
            conn.prepare(
                "SELECT path, video_offset_ms FROM clips
                 WHERE game_id = ? AND source != 'reel' ORDER BY start_ms, id",
            )?
            .query_map([game_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
        })
        .map_err(db_err)?;
    if clips.is_empty() {
        return Err(io::Error::other("this game has no clips to join"));
    }
    let movies = clips
        .iter()
        .map(|(path, _)| media::read(Path::new(path)))
        .collect::<io::Result<Vec<_>>>()?;
    let reel = media::join(&movies).map_err(io::Error::other)?;
    let file: PathBuf = folder.join("clips").join(format!("{game_id}-reel.mp4"));
    let tmp_name = file.with_extension("new.mp4");
    let size = media::write(&tmp_name, &reel)?;
    let old: Vec<(i64, String)> = db
        .with(|conn| {
            conn.prepare("SELECT id, path FROM clips WHERE game_id = ? AND source = 'reel'")?
                .query_map([game_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .map_err(db_err)?;
    for (id, path) in old {
        std::fs::remove_file(&path).ok();
        db.with(|conn| conn.execute("DELETE FROM clips WHERE id = ?", [id]))
            .map_err(db_err)?;
    }
    std::fs::rename(&tmp_name, &file)?;
    let duration = media::duration_ms(&reel);
    let offset = clips[0].1;
    insert(
        db,
        game_id,
        None,
        &file,
        (0, duration),
        ("reel", "reel", "Highlights"),
        size,
        now_ms,
        offset,
    )
}

#[allow(clippy::too_many_arguments)]
fn insert(
    db: &Database,
    game_id: i64,
    recording_id: Option<i64>,
    file: &Path,
    (start, end): (u64, u64),
    (source, kind, title): (&str, &str, &str),
    size: u64,
    now_ms: i64,
    offset_ms: i64,
) -> io::Result<i64> {
    db.with(|conn| {
        conn.execute(
            "INSERT OR REPLACE INTO clips
               (game_id, recording_id, path, start_ms, end_ms, source, kind, title, favorite,
                size_bytes, created_at, video_offset_ms)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?)",
            params![
                game_id,
                recording_id,
                file.display().to_string(),
                start as i64,
                end as i64,
                source,
                kind,
                title,
                size as i64,
                now_ms,
                offset_ms
            ],
        )?;
        Ok(conn.last_insert_rowid())
    })
    .map_err(db_err)
}

/// A bookmark at `game_time_ms` in a game's event log, numbered after the
/// game's earlier bookmarks so it never collides with the feed's events.
pub fn add_bookmark(db: &Database, game_id: i64, game_time_ms: i64) -> io::Result<GameEvent> {
    use super::events::{BOOKMARK_KIND, BOOKMARK_SEQ_BASE};
    db.with(|conn| {
        let seq: i64 = conn.query_row(
            "SELECT COALESCE(MAX(seq) + 1, ?) FROM game_events WHERE game_id = ? AND seq >= ?",
            params![BOOKMARK_SEQ_BASE, game_id, BOOKMARK_SEQ_BASE],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO game_events (game_id, seq, kind, game_time_ms, killer_side)
             VALUES (?, ?, ?, ?, 'me')",
            params![game_id, seq, BOOKMARK_KIND, game_time_ms],
        )?;
        Ok(GameEvent {
            seq,
            kind: BOOKMARK_KIND.into(),
            game_time_ms,
            killer: None,
            victim: None,
            assisters: Vec::new(),
            detail: serde_json::json!({}),
        })
    })
    .map_err(db_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::capture::{Packet, VideoFormat};
    use crate::recording::events::{BOOKMARK_SEQ_BASE, game_events};
    use crate::recording::media::FragmentWriter;

    const AVCC: &str =
        "0142c00dffe100186742c00dd90141fb0110000003001000000303c0f142a48001000568cb83cb20";

    /// A 10 s, 30 fps game video with a keyframe each second, kept as the
    /// game's full recording at `-60 s` offset.
    fn setup(name: &str) -> (PathBuf, Database) {
        let dir = std::env::temp_dir().join(format!("bmt-editing-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("games")).unwrap();
        let db = Database::open(&dir, 0).unwrap();
        let avcc = (0..AVCC.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&AVCC[i..i + 2], 16).unwrap())
            .collect();
        let format = VideoFormat {
            width: 320,
            height: 240,
            avcc,
        };
        let partial = dir.join("games/1.partial.mp4");
        let mut writer = FragmentWriter::create(&partial, &format, None).unwrap();
        for frame in 0..300i64 {
            writer
                .push_video(Packet {
                    pts_us: frame * 33_333,
                    keyframe: frame % 30 == 0,
                    data: vec![0, 0, 0, 2, 0x65, frame as u8],
                })
                .unwrap();
        }
        writer.finish().unwrap();
        let full = dir.join("games/1.mp4");
        let size = media::write(&full, &media::read(&partial).unwrap()).unwrap();
        db.with(|conn| {
            conn.execute(
                "INSERT INTO recordings VALUES (7, 1, ?, -60000, 10000, ?, 320, 240, 30, 0, 0)",
                params![full.display().to_string(), size as i64],
            )
        })
        .unwrap();
        (dir, db)
    }

    fn clip_row(db: &Database, id: i64) -> (String, String, i64, i64, Option<i64>) {
        db.with(|conn| {
            conn.query_row(
                "SELECT source, title, start_ms, end_ms, recording_id FROM clips WHERE id = ?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
        })
        .unwrap()
    }

    #[test]
    fn a_manual_clip_opens_on_a_keyframe_and_names_its_game_time() {
        let (dir, db) = setup("manual");
        let id = create_manual_clip(&db, &dir, 1, 2_500, 5_200, 1).unwrap();
        let (source, title, start, end, recording) = clip_row(&db, id);
        // The keyframe at frame 60, 1999.98 ms in
        assert_eq!(
            (source.as_str(), start, recording),
            ("manual", 1_999, Some(7))
        );
        assert!((5_200..=5_300).contains(&end), "{end}");
        // Video 2.0 s at a -60 s offset is game time 62 s
        assert_eq!(title, "Clip at 1:02");
        assert!(create_manual_clip(&db, &dir, 1, 5_000, 4_000, 1).is_err());
        assert!(
            create_manual_clip(&db, &dir, 2, 0, 1_000, 1).is_err(),
            "no full game kept"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_reel_joins_every_clip_and_replaces_the_last_one() {
        let (dir, db) = setup("reel");
        assert!(create_reel(&db, &dir, 1, 1).is_err(), "nothing to join yet");
        create_manual_clip(&db, &dir, 1, 1_000, 3_000, 1).unwrap();
        create_manual_clip(&db, &dir, 1, 6_000, 7_500, 1).unwrap();
        let first = create_reel(&db, &dir, 1, 2).unwrap();
        let (source, title, start, end, _) = clip_row(&db, first);
        assert_eq!(
            (source.as_str(), title.as_str(), start),
            ("reel", "Highlights", 0)
        );
        // About 2 s + 1.5 s of the game, back to back
        assert!((3_400..=3_700).contains(&end), "{end}");
        create_reel(&db, &dir, 1, 3).unwrap();
        let reels: i64 = db
            .with(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM clips WHERE source = 'reel'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_eq!(reels, 1);
        assert!(dir.join("clips/1-reel.mp4").exists());
        assert!(!dir.join("clips/1-reel.new.mp4").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bookmarks_number_after_the_feed_and_each_other() {
        let (dir, db) = setup("bookmark");
        let first = add_bookmark(&db, 1, 90_000).unwrap();
        let second = add_bookmark(&db, 1, 95_500).unwrap();
        assert_eq!(
            (first.seq, second.seq),
            (BOOKMARK_SEQ_BASE, BOOKMARK_SEQ_BASE + 1)
        );
        let events = db.with(|conn| game_events(conn, 1)).unwrap();
        assert_eq!(
            events
                .iter()
                .map(|e| (e.kind.as_str(), e.game_time_ms))
                .collect::<Vec<_>>(),
            [("Bookmark", 90_000), ("Bookmark", 95_500)]
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
