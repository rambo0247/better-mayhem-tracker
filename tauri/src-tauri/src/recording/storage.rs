//! Where recordings live and how much room they take.

use std::path::{Path, PathBuf};

use super::settings::RecordingSettings;
use crate::paths::Paths;

/// The folder Settings names, or `recordings` beside the data folder.
pub fn folder(settings: &RecordingSettings, paths: &Paths) -> std::io::Result<PathBuf> {
    match settings.folder.as_deref().filter(|f| !f.is_empty()) {
        Some(dir) => {
            std::fs::create_dir_all(dir)?;
            Ok(PathBuf::from(dir))
        }
        None => paths.recordings_dir(),
    }
}

/// Bytes under `dir`, every file at any depth. A file that vanishes while
/// counting counts as nothing.
pub fn usage(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => usage(&entry.path()),
            Ok(_) => entry.metadata().map_or(0, |m| m.len()),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_counts_every_file_at_any_depth() {
        let dir = std::env::temp_dir().join(format!("bmt-usage-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("clips/thumbs")).unwrap();
        std::fs::write(dir.join("game.mp4"), [0u8; 100]).unwrap();
        std::fs::write(dir.join("clips/a.mp4"), [0u8; 20]).unwrap();
        std::fs::write(dir.join("clips/thumbs/a.jpg"), [0u8; 3]).unwrap();
        assert_eq!(usage(&dir), 123);
        assert_eq!(usage(&dir.join("missing")), 0);
        std::fs::remove_dir_all(&dir).ok();
    }
}
