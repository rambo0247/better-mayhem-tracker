//! What Settings says about a macOS privacy grant. The OS only answers
//! granted or not; whether that "not" is a first ask, a refusal, a grant that
//! needs a restart, or a grant an update took away comes from what this app
//! remembers. macOS ties each grant to the signature of the build that got
//! it: releases signed ad hoc, before 1.4.2, each lost them on update, and a
//! change of signing certificate would again.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::Connection;

use super::capture::PermissionState;
use crate::db::js::Cell;
use crate::db::settings::{get_setting, set_setting};

/// What the app remembers about one grant across runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct History {
    pub asked_before: bool,
    pub granted_before: bool,
}

/// The state Settings shows. `raw` is the recorder's answer; only a "not
/// granted" is refined.
pub fn refine(raw: PermissionState, history: History, asked_this_run: bool) -> PermissionState {
    if !matches!(
        raw,
        PermissionState::Denied | PermissionState::NotDetermined
    ) {
        return raw;
    }
    if asked_this_run {
        // macOS applies a new grant only to the next launch
        PermissionState::NeedsRestart
    } else if history.granted_before {
        PermissionState::Lost
    } else if history.asked_before {
        PermissionState::Denied
    } else {
        PermissionState::NotDetermined
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Screen,
    Microphone,
    Keyboard,
}

impl Grant {
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Screen => ("recording_screen_asked", "recording_screen_granted"),
            Self::Microphone => ("recording_mic_asked", "recording_mic_granted"),
            Self::Keyboard => ("recording_keyboard_asked", "recording_keyboard_granted"),
        }
    }
}

/// Which grants this process has asked for.
#[derive(Default)]
pub struct AskedThisRun {
    screen: AtomicBool,
    microphone: AtomicBool,
    keyboard: AtomicBool,
}

impl AskedThisRun {
    fn flag(&self, grant: Grant) -> &AtomicBool {
        match grant {
            Grant::Screen => &self.screen,
            Grant::Microphone => &self.microphone,
            Grant::Keyboard => &self.keyboard,
        }
    }

    pub fn mark(&self, grant: Grant) {
        self.flag(grant).store(true, Ordering::SeqCst);
    }

    pub fn get(&self, grant: Grant) -> bool {
        self.flag(grant).load(Ordering::SeqCst)
    }
}

fn flag(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    Ok(matches!(get_setting(conn, key)?, Cell::Text(t) if t == "true"))
}

/// Refines `raw` from the stored history, and remembers a grant seen now.
pub fn observe(
    conn: &Connection,
    grant: Grant,
    raw: PermissionState,
    asked_this_run: bool,
) -> rusqlite::Result<PermissionState> {
    let (asked_key, granted_key) = grant.keys();
    if raw == PermissionState::Granted {
        set_setting(conn, granted_key, "true")?;
        set_setting(conn, asked_key, "true")?;
    }
    let history = History {
        asked_before: flag(conn, asked_key)?,
        granted_before: flag(conn, granted_key)?,
    };
    Ok(refine(raw, history, asked_this_run))
}

/// Remembers that the app asked, so a later "not granted" reads as a refusal.
pub fn remember_asked(conn: &Connection, grant: Grant) -> rusqlite::Result<()> {
    set_setting(conn, grant.keys().0, "true")
}

#[cfg(test)]
mod tests {
    use super::PermissionState::*;
    use super::*;

    const NEW: History = History {
        asked_before: false,
        granted_before: false,
    };
    const ASKED: History = History {
        asked_before: true,
        granted_before: false,
    };
    const HAD_IT: History = History {
        asked_before: true,
        granted_before: true,
    };

    #[test]
    fn a_grant_or_a_platform_answer_passes_through() {
        for raw in [Granted, NotNeeded, Unsupported] {
            assert_eq!(refine(raw, HAD_IT, true), raw);
        }
    }

    #[test]
    fn a_missing_grant_reads_from_what_the_app_remembers() {
        assert_eq!(refine(NotDetermined, NEW, false), NotDetermined);
        assert_eq!(refine(Denied, ASKED, false), Denied);
        // An update re-signed the app and the grant went with the old build
        assert_eq!(refine(Denied, HAD_IT, false), Lost);
        // Asked in this run: a grant made now only applies after a restart
        assert_eq!(refine(Denied, ASKED, true), NeedsRestart);
        assert_eq!(refine(NotDetermined, HAD_IT, true), NeedsRestart);
    }

    #[test]
    fn a_grant_seen_once_makes_its_later_loss_read_as_lost() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        assert_eq!(
            observe(&conn, Grant::Screen, Denied, false).unwrap(),
            NotDetermined
        );
        assert_eq!(
            observe(&conn, Grant::Screen, Granted, false).unwrap(),
            Granted
        );
        assert_eq!(observe(&conn, Grant::Screen, Denied, false).unwrap(), Lost);
        assert_eq!(
            observe(&conn, Grant::Microphone, Denied, false).unwrap(),
            NotDetermined
        );
        remember_asked(&conn, Grant::Microphone).unwrap();
        assert_eq!(
            observe(&conn, Grant::Microphone, Denied, false).unwrap(),
            Denied
        );
    }
}
