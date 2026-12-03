//! The Recording section of Settings: one JSON value under the `recording`
//! key, written by the page through `setSetting`. Defaults live in
//! `src/lib/recording-defaults.json`, which the page reads too, and a stored
//! value is laid over them field by field, so a value from an older or newer
//! build keeps every field it can and takes the default for the rest.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::capture::Quality;
use super::retention::{Kind, Limits};
use crate::db::js::Cell;
use crate::db::settings::get_setting;

pub const RECORDING_SETTING: &str = "recording";
/// Set once the recording setup dialog has been closed: `SETUP_SEEN` in
/// `src/lib/recordingSetup.ts`.
pub const SETUP_SEEN_SETTING: &str = "recording_setup_seen";

const DEFAULTS: &str = include_str!("../../../src/lib/recording-defaults.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Keep {
    Clips,
    FullGame,
    Both,
}

impl Keep {
    pub fn clips(self) -> bool {
        matches!(self, Self::Clips | Self::Both)
    }

    pub fn full_game(self) -> bool {
        matches!(self, Self::FullGame | Self::Both)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipEvents {
    pub double_kill: bool,
    pub triple_kill: bool,
    pub quadra_kill: bool,
    pub penta_kill: bool,
    pub ace: bool,
    pub first_blood: bool,
    /// A kill streak of 5 or more
    pub kill_streak: bool,
    pub deaths: bool,
    pub bookmarks: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSource {
    pub enabled: bool,
    /// Percent, 0 to 200
    pub volume: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingSettings {
    pub enabled: bool,
    pub keep: Keep,
    pub clip_events: ClipEvents,
    pub ally_multikills: bool,
    pub seconds_before: u32,
    pub seconds_after: u32,
    pub quality: Quality,
    /// Everything the computer plays: the game, voice chat, music
    pub desktop_audio: AudioSource,
    /// An output device id from the recorder's list; none is the system
    /// default. macOS records the whole system mix, whichever device plays it.
    pub desktop_device: Option<String>,
    pub mic_audio: AudioSource,
    /// A device id from the recorder's list; none is the system default
    pub mic_device: Option<String>,
    pub bookmark_hotkey: bool,
    pub hotkey: String,
    /// None is `recordings` beside the data folder
    pub folder: Option<String>,
    pub max_storage_gb: u32,
    /// Over the storage limit, which kind goes first: full games (the
    /// default, as they take the most room) or clips
    pub delete_first: Kind,
    /// Full recordings older than this are deleted; clips stay
    pub keep_full_games_days: u32,
    /// Favorite clips and full games are left out of both deletions
    pub keep_favorites: bool,
}

impl Default for RecordingSettings {
    fn default() -> Self {
        serde_json::from_str(DEFAULTS).expect("recording-defaults.json is a RecordingSettings")
    }
}

/// Lays `stored` over `base`: objects key by key, anything else only where
/// its JSON kind matches the default's, or the default is null.
fn overlay(base: &mut Value, stored: &Value) {
    match (base, stored) {
        (Value::Object(base), Value::Object(stored)) => {
            for (key, value) in stored {
                if let Some(slot) = base.get_mut(key) {
                    overlay(slot, value);
                }
            }
        }
        (slot, value) => {
            let same_kind = std::mem::discriminant(slot) == std::mem::discriminant(value);
            if slot.is_null() || same_kind {
                *slot = value.clone();
            }
        }
    }
}

impl RecordingSettings {
    /// The stored value over the defaults, then clamped into range. Anything
    /// unreadable is the defaults.
    pub fn parse(stored: Option<&str>) -> Self {
        let mut value: Value = serde_json::from_str(DEFAULTS).expect("valid defaults");
        if let Some(mut stored) = stored.and_then(|s| serde_json::from_str::<Value>(s).ok()) {
            // Before desktop audio, the game's own audio was the main source
            if let Value::Object(map) = &mut stored
                && !map.contains_key("desktopAudio")
                && let Some(game) = map.get("gameAudio").cloned()
            {
                map.insert("desktopAudio".into(), game);
            }
            overlay(&mut value, &stored);
        }
        let mut settings: Self = serde_json::from_value(value).unwrap_or_default();
        settings.clamp();
        settings
    }

    fn clamp(&mut self) {
        self.seconds_before = self.seconds_before.min(60);
        self.seconds_after = self.seconds_after.min(60);
        for source in [&mut self.desktop_audio, &mut self.mic_audio] {
            source.volume = source.volume.min(200);
        }
        self.max_storage_gb = self.max_storage_gb.max(1);
        if super::bookmark_key::BookmarkKey::parse(&self.hotkey).is_none() {
            self.hotkey = Self::default().hotkey;
        }
    }

    pub fn max_storage_bytes(&self) -> u64 {
        u64::from(self.max_storage_gb) * 1_000_000_000
    }

    pub fn retention_limits(&self) -> Limits {
        Limits {
            keep_full_days: self.keep_full_games_days,
            cap_bytes: self.max_storage_bytes(),
            first: self.delete_first,
            keep_favorites: self.keep_favorites,
        }
    }

    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let stored = match get_setting(conn, RECORDING_SETTING)? {
            Cell::Text(text) => Some(text),
            _ => None,
        };
        Ok(Self::parse(stored.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_audio_saved_before_desktop_audio_carries_over() {
        let settings = RecordingSettings::parse(Some(
            r#"{"gameAudio": {"enabled": false, "volume": 40}, "discordAudio": {"enabled": true, "volume": 100}}"#,
        ));
        assert_eq!(
            settings.desktop_audio,
            AudioSource {
                enabled: false,
                volume: 40
            }
        );
        // Saved after the change, desktop audio is read as it is
        let settings = RecordingSettings::parse(Some(
            r#"{"gameAudio": {"enabled": false, "volume": 40}, "desktopAudio": {"enabled": true, "volume": 90}}"#,
        ));
        assert_eq!(settings.desktop_audio.volume, 90);
    }

    #[test]
    fn what_goes_first_over_the_limit_is_read_and_defaults_to_full_games() {
        let before = RecordingSettings::parse(Some(r#"{"maxStorageGb": 50}"#));
        assert_eq!(before.retention_limits().first, Kind::FullGame);
        let clips = RecordingSettings::parse(Some(r#"{"deleteFirst": "clip"}"#));
        assert_eq!(
            clips.retention_limits(),
            Limits {
                keep_full_days: 7,
                cap_bytes: 20_000_000_000,
                first: Kind::Clip,
                keep_favorites: true,
            }
        );
    }

    #[test]
    fn the_defaults_file_is_the_whole_shape_and_matches_the_spec() {
        let settings = RecordingSettings::default();
        let again: Value = serde_json::to_value(&settings).unwrap();
        assert_eq!(again, serde_json::from_str::<Value>(DEFAULTS).unwrap());
        assert!(!settings.enabled);
        assert_eq!(settings.keep, Keep::Clips);
        assert_eq!(settings.quality, Quality::P1080At60);
        assert_eq!((settings.seconds_before, settings.seconds_after), (15, 5));
        assert!(settings.clip_events.triple_kill && !settings.clip_events.double_kill);
        assert!(settings.desktop_audio.enabled && settings.desktop_device.is_none());
        assert!(!settings.mic_audio.enabled && !settings.bookmark_hotkey);
        assert_eq!(
            (settings.max_storage_gb, settings.keep_full_games_days),
            (20, 7)
        );
        assert_eq!(settings.delete_first, Kind::FullGame);
    }

    #[test]
    fn a_stored_bookmark_key_is_kept_only_if_settings_could_have_stored_it() {
        let chord = RecordingSettings::parse(Some(r#"{"hotkey": "Ctrl+Shift+KeyB"}"#));
        assert_eq!(chord.hotkey, "Ctrl+Shift+KeyB");
        let unknown = RecordingSettings::parse(Some(r#"{"hotkey": "Hyper+Q"}"#));
        assert_eq!(unknown.hotkey, "F9");
    }

    #[test]
    fn a_stored_value_keeps_its_fields_and_takes_defaults_for_the_rest() {
        let settings = RecordingSettings::parse(Some(
            r#"{"enabled": true, "clipEvents": {"deaths": true}, "folder": "/v", "unknown": 1}"#,
        ));
        assert!(settings.enabled && settings.clip_events.deaths);
        assert!(
            settings.clip_events.triple_kill,
            "untouched field keeps its default"
        );
        assert_eq!(settings.folder.as_deref(), Some("/v"));
    }

    #[test]
    fn a_wrongly_typed_field_takes_its_default_and_numbers_are_clamped() {
        let settings = RecordingSettings::parse(Some(
            r#"{"enabled": "yes", "secondsBefore": 900, "desktopAudio": {"volume": 1000}, "maxStorageGb": 0}"#,
        ));
        assert!(!settings.enabled);
        assert_eq!(settings.seconds_before, 60);
        assert_eq!(settings.desktop_audio.volume, 200);
        assert_eq!(settings.max_storage_gb, 1);
    }

    #[test]
    fn garbage_is_the_defaults() {
        assert_eq!(
            RecordingSettings::parse(Some("{")),
            RecordingSettings::default()
        );
        assert_eq!(
            RecordingSettings::parse(Some(r#"{"quality": "8k"}"#)),
            RecordingSettings::default()
        );
    }
}
