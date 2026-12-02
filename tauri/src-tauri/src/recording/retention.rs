//! What stays on disk. Full recordings older than the setting go first; then,
//! while the folder is over its cap, the oldest of the kind the setting picks
//! (full recordings by default, or clips), then the oldest of the other.
//! Favorites are never deleted while the setting keeps them. Choosing is
//! pure ([`select`]); [`apply`] deletes files before rows and [`reconcile`]
//! drops rows whose file is gone and files no row names, so a crash part way
//! leaves nothing the next run can't finish.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

use super::library::jpeg_beside;

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    FullGame,
    Clip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub id: i64,
    pub created_at: i64,
    pub size_bytes: u64,
    pub favorite: bool,
}

/// How much the folder keeps: the settings retention reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub keep_full_days: u32,
    pub cap_bytes: u64,
    /// Over the cap, the kind that goes first
    pub first: Kind,
    /// Favorites are never deleted
    pub keep_favorites: bool,
}

/// The items to delete, in order.
pub fn select(items: &[Item], limits: Limits, now_ms: i64) -> Vec<Item> {
    let Limits {
        keep_full_days,
        cap_bytes,
        first,
        keep_favorites,
    } = limits;
    let kept = |i: &Item| keep_favorites && i.favorite;
    let oldest_kept = now_ms - i64::from(keep_full_days) * DAY_MS;
    let mut doomed: Vec<Item> = items
        .iter()
        .filter(|i| i.kind == Kind::FullGame && !kept(i) && i.created_at < oldest_kept)
        .cloned()
        .collect();
    let mut total: u64 = items
        .iter()
        .filter(|i| !doomed.contains(i))
        .map(|i| i.size_bytes)
        .sum();
    let mut candidates: Vec<&Item> = items
        .iter()
        .filter(|i| !kept(i) && !doomed.contains(i))
        .collect();
    // The kind that goes first, then the other, each oldest first
    candidates.sort_by_key(|i| (i.kind != first, i.created_at, i.id));
    for item in candidates {
        if total <= cap_bytes {
            break;
        }
        total -= item.size_bytes;
        doomed.push(item.clone());
    }
    doomed
}

fn table(kind: Kind) -> &'static str {
    match kind {
        Kind::FullGame => "recordings",
        Kind::Clip => "clips",
    }
}

/// Every recording and clip the database lists.
pub fn items(conn: &Connection) -> rusqlite::Result<Vec<Item>> {
    let mut out = Vec::new();
    for kind in [Kind::FullGame, Kind::Clip] {
        let mut stmt = conn.prepare(&format!(
            "SELECT id, created_at, size_bytes, favorite FROM {}",
            table(kind)
        ))?;
        for row in stmt.query_map([], |r| {
            Ok(Item {
                kind,
                id: r.get(0)?,
                created_at: r.get(1)?,
                size_bytes: r.get::<_, i64>(2)?.max(0) as u64,
                favorite: r.get::<_, i64>(3)? != 0,
            })
        })? {
            out.push(row?);
        }
    }
    Ok(out)
}

/// Deletes one item: its files, then its row. A full game's clips stay and
/// lose their link to it.
pub fn delete(conn: &Connection, kind: Kind, id: i64) -> rusqlite::Result<()> {
    let files: Vec<Option<String>> = match kind {
        Kind::FullGame => conn
            .query_row("SELECT path FROM recordings WHERE id = ?", [id], |r| {
                let video: String = r.get(0)?;
                let cover = jpeg_beside(Path::new(&video)).display().to_string();
                Ok(vec![Some(video), Some(cover)])
            })
            .unwrap_or_default(),
        Kind::Clip => conn
            .query_row(
                "SELECT path, thumbnail_path FROM clips WHERE id = ?",
                [id],
                |r| Ok(vec![r.get(0)?, r.get(1)?]),
            )
            .unwrap_or_default(),
    };
    for file in files.into_iter().flatten() {
        std::fs::remove_file(&file).ok();
    }
    if kind == Kind::FullGame {
        conn.execute(
            "UPDATE clips SET recording_id = NULL WHERE recording_id = ?",
            [id],
        )?;
    }
    conn.execute(
        &format!("DELETE FROM {} WHERE id = ?", table(kind)),
        params![id],
    )?;
    Ok(())
}

/// Rows whose file is gone, and media files under `folder` no row names
/// (a cut or a write a crash interrupted). In-progress captures
/// (`*.partial.mp4`) and their sidecars are left alone.
pub fn reconcile(conn: &Connection, folder: &Path) -> rusqlite::Result<()> {
    let mut named = HashSet::new();
    for (sql, kind) in [
        ("SELECT id, path, NULL FROM recordings", Kind::FullGame),
        ("SELECT id, path, thumbnail_path FROM clips", Kind::Clip),
    ] {
        let rows: Vec<(i64, String, Option<String>)> = conn
            .prepare(sql)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, path, thumb) in rows {
            if Path::new(&path).exists() {
                if kind == Kind::FullGame {
                    named.insert(jpeg_beside(Path::new(&path)));
                }
                named.insert(PathBuf::from(path));
                named.extend(thumb.map(PathBuf::from));
            } else {
                delete(conn, kind, id)?;
            }
        }
    }
    for sub in ["games", "clips"] {
        let Ok(entries) = std::fs::read_dir(folder.join(sub)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let ours = name.ends_with(".mp4") || name.ends_with(".jpg") || name.ends_with(".tmp");
            if ours && !name.contains(".partial.") && !named.contains(&path) {
                std::fs::remove_file(&path).ok();
            }
        }
    }
    Ok(())
}

/// Brings the folder within the settings: reconcile, then delete what
/// [`select`] picks. Safe to run any number of times, and again after a crash.
pub fn apply(
    conn: &Connection,
    folder: &Path,
    limits: Limits,
    now_ms: i64,
) -> rusqlite::Result<Vec<Item>> {
    reconcile(conn, folder)?;
    trim(conn, limits, now_ms)
}

/// Deletes what [`select`] picks, without [`reconcile`]: for a change of
/// settings, which can come while a clip is being cut and its file has no
/// row yet.
pub fn trim(conn: &Connection, limits: Limits, now_ms: i64) -> rusqlite::Result<Vec<Item>> {
    let doomed = select(&items(conn)?, limits, now_ms);
    for item in &doomed {
        delete(conn, item.kind, item.id)?;
    }
    Ok(doomed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 100 * DAY_MS;

    fn item(kind: Kind, id: i64, days_old: i64, mb: u64, favorite: bool) -> Item {
        Item {
            kind,
            id,
            created_at: NOW - days_old * DAY_MS,
            size_bytes: mb * 1_000_000,
            favorite,
        }
    }

    fn limits(cap_bytes: u64, first: Kind) -> Limits {
        Limits {
            keep_full_days: 7,
            cap_bytes,
            first,
            keep_favorites: true,
        }
    }

    fn ids(items: &[Item]) -> Vec<(Kind, i64)> {
        items.iter().map(|i| (i.kind, i.id)).collect()
    }

    #[test]
    fn full_games_past_their_days_go_whatever_the_room() {
        let items = [
            item(Kind::FullGame, 1, 8, 500, false),
            item(Kind::FullGame, 2, 6, 500, false),
            item(Kind::Clip, 3, 30, 10, false),
        ];
        assert_eq!(
            ids(&select(&items, limits(u64::MAX, Kind::FullGame), NOW)),
            [(Kind::FullGame, 1)]
        );
    }

    #[test]
    fn over_the_cap_set_to_clips_the_oldest_clips_go_first_then_full_games() {
        let items = [
            item(Kind::FullGame, 1, 2, 600, false),
            item(Kind::Clip, 2, 5, 100, false),
            item(Kind::Clip, 3, 1, 100, false),
            item(Kind::Clip, 4, 9, 100, true),
            item(Kind::Clip, 5, 3, 100, false),
        ];
        // 1000 MB against an 800 MB cap: the two oldest plain clips are enough
        assert_eq!(
            ids(&select(&items, limits(800_000_000, Kind::Clip), NOW)),
            [(Kind::Clip, 2), (Kind::Clip, 5)]
        );
        // Against 250 MB every plain clip goes, then the full game
        assert_eq!(
            ids(&select(&items, limits(250_000_000, Kind::Clip), NOW)),
            [
                (Kind::Clip, 2),
                (Kind::Clip, 5),
                (Kind::Clip, 3),
                (Kind::FullGame, 1)
            ]
        );
    }

    #[test]
    fn over_the_cap_by_default_the_oldest_full_games_go_first_and_clips_stay() {
        let items = [
            item(Kind::FullGame, 1, 3, 2000, false),
            item(Kind::FullGame, 2, 1, 2000, false),
            item(Kind::FullGame, 3, 2, 2000, true),
            item(Kind::Clip, 4, 5, 50, false),
            item(Kind::Clip, 5, 1, 50, false),
        ];
        // 6100 MB against a 4500 MB cap: the oldest plain full game is enough
        assert_eq!(
            ids(&select(&items, limits(4_500_000_000, Kind::FullGame), NOW)),
            [(Kind::FullGame, 1)]
        );
        // Against 2050 MB both plain full games go, then the oldest clip
        assert_eq!(
            ids(&select(&items, limits(2_050_000_000, Kind::FullGame), NOW)),
            [(Kind::FullGame, 1), (Kind::FullGame, 2), (Kind::Clip, 4)]
        );
    }

    #[test]
    fn favorites_are_never_deleted_even_over_the_cap() {
        let items = [item(Kind::Clip, 1, 50, 900, true)];
        assert!(select(&items, limits(1, Kind::Clip), NOW).is_empty());
    }

    #[test]
    fn a_favorite_full_game_outlives_its_days() {
        let items = [item(Kind::FullGame, 1, 30, 900, true)];
        assert!(select(&items, limits(u64::MAX, Kind::FullGame), NOW).is_empty());
    }

    #[test]
    fn with_favorites_not_kept_they_go_like_any_other() {
        let items = [
            item(Kind::FullGame, 1, 30, 900, true),
            item(Kind::Clip, 2, 9, 100, true),
            item(Kind::Clip, 3, 1, 100, false),
        ];
        let open = Limits {
            keep_favorites: false,
            ..limits(150_000_000, Kind::Clip)
        };
        assert_eq!(
            ids(&select(&items, open, NOW)),
            [(Kind::FullGame, 1), (Kind::Clip, 2)]
        );
    }

    #[test]
    fn deleted_old_games_count_toward_the_room_made() {
        let items = [
            item(Kind::FullGame, 1, 30, 900, false),
            item(Kind::Clip, 2, 40, 100, false),
        ];
        assert_eq!(
            ids(&select(&items, limits(500_000_000, Kind::FullGame), NOW)),
            [(Kind::FullGame, 1)]
        );
    }

    fn db(dir: &Path) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::db::migrations::RECORDING_TABLES)
            .unwrap();
        std::fs::create_dir_all(dir.join("games")).unwrap();
        std::fs::create_dir_all(dir.join("clips")).unwrap();
        conn
    }

    fn file(dir: &Path, name: &str, bytes: usize) -> String {
        let path = dir.join(name);
        std::fs::write(&path, vec![0u8; bytes]).unwrap();
        path.display().to_string()
    }

    /// A trim deletes what the limits pick, files and rows, and leaves a
    /// file no row names: a clip being cut has no row yet.
    #[test]
    fn a_trim_deletes_the_picked_and_leaves_unnamed_files() {
        let dir = std::env::temp_dir().join(format!("bmt-trim-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = db(&dir);
        let old = file(&dir, "games/1.mp4", 10);
        let starred = file(&dir, "games/2.mp4", 10);
        let cutting = file(&dir, "clips/9.mp4.tmp", 10);
        for (id, path, favorite) in [(1, &old, 0), (2, &starred, 1)] {
            conn.execute(
                "INSERT INTO recordings (id, game_id, path, video_offset_ms, duration_ms,
                   size_bytes, width, height, fps, created_at, favorite)
                 VALUES (?, ?, ?, 0, 1000, 10, 2, 2, 60, ?, ?)",
                params![id, id, path, NOW - 30 * DAY_MS, favorite],
            )
            .unwrap();
        }
        let gone = trim(&conn, limits(u64::MAX, Kind::FullGame), NOW).unwrap();
        assert_eq!(ids(&gone), [(Kind::FullGame, 1)]);
        assert!(!Path::new(&old).exists());
        assert!(Path::new(&starred).exists());
        assert!(Path::new(&cutting).exists());
        let left: i64 = conn
            .query_row("SELECT count(*) FROM recordings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_deletes_files_and_rows_keeps_clips_and_converges() {
        let dir = std::env::temp_dir().join(format!("bmt-retention-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let conn = db(&dir);
        let game = file(&dir, "games/1.mp4", 10);
        let cover = file(&dir, "games/1.jpg", 1);
        let kept = file(&dir, "games/4.mp4", 10);
        let kept_cover = file(&dir, "games/4.jpg", 1);
        let clip = file(&dir, "clips/2.mp4", 10);
        let thumb = file(&dir, "clips/2.jpg", 1);
        let orphan = file(&dir, "clips/9.mp4", 1);
        let partial = file(&dir, "games/3.partial.mp4", 1);
        conn.execute(
            "INSERT INTO recordings VALUES (1, 1, ?, 0, 1000, 10, 2, 2, 60, ?, 0)",
            params![game, NOW - 9 * DAY_MS],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO recordings VALUES (4, 4, ?, 0, 1000, 10, 2, 2, 60, ?, 0)",
            params![kept, NOW],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO clips (id, game_id, recording_id, path, start_ms, end_ms, source, kind,
               title, favorite, thumbnail_path, size_bytes, created_at)
             VALUES (2, 1, 1, ?, 0, 10, 'auto', 'ace', 'Ace', 0, ?, 11, ?)",
            params![clip, thumb, NOW],
        )
        .unwrap();
        // A clip row whose file a crash already removed
        conn.execute(
            "INSERT INTO clips (id, game_id, path, start_ms, end_ms, source, kind, title,
               size_bytes, created_at) VALUES (5, 1, '/gone.mp4', 0, 1, 'auto', 'ace', 'Ace', 1, 0)",
            [],
        )
        .unwrap();

        let gone = apply(&conn, &dir, limits(u64::MAX, Kind::FullGame), NOW).unwrap();
        assert_eq!(ids(&gone), [(Kind::FullGame, 1)]);
        assert!(!Path::new(&game).exists() && !Path::new(&orphan).exists());
        assert!(!Path::new(&cover).exists(), "a game's cover goes with it");
        assert!(Path::new(&kept).exists() && Path::new(&kept_cover).exists());
        assert!(Path::new(&clip).exists() && Path::new(&thumb).exists());
        assert!(
            Path::new(&partial).exists(),
            "a capture in progress is not ours to touch"
        );
        let clips: Vec<(i64, Option<i64>)> = conn
            .prepare("SELECT id, recording_id FROM clips")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(clips, [(2, None)]);
        // A second run finds nothing left to do
        assert!(
            apply(&conn, &dir, limits(u64::MAX, Kind::FullGame), NOW)
                .unwrap()
                .is_empty()
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
