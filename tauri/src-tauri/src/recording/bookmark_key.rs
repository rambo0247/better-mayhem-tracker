//! The bookmark key as Settings stores it: any of Ctrl, Alt and Shift, then
//! one key, joined by "+", as in "F9" or "Ctrl+Shift+KeyB". Keys go by the
//! names the web's `KeyboardEvent.code` gives them, which the global shortcut
//! parser reads too. `bookmark-keys.json` lists the keys Settings takes, each
//! with its macOS virtual key code, or null for a key Mac keyboards lack.

use std::collections::BTreeMap;
use std::sync::LazyLock;

const KEYS_JSON: &str = include_str!("../../../src/lib/bookmark-keys.json");

static KEYS: LazyLock<BTreeMap<String, Option<u16>>> = LazyLock::new(|| {
    serde_json::from_str(KEYS_JSON).expect("bookmark-keys.json maps key names to key codes")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkKey {
    pub modifiers: Modifiers,
    /// A `KeyboardEvent.code` name from the list
    pub code: String,
}

impl BookmarkKey {
    /// The key Settings stores, or none for anything else: an unknown key, a
    /// modifier named twice or after the key, or no key at all.
    pub fn parse(stored: &str) -> Option<Self> {
        let mut parts: Vec<&str> = stored.split('+').collect();
        let code = parts.pop()?;
        KEYS.contains_key(code).then_some(())?;
        let mut modifiers = Modifiers::default();
        for part in parts {
            let slot = match part {
                "Ctrl" => &mut modifiers.ctrl,
                "Alt" => &mut modifiers.alt,
                "Shift" => &mut modifiers.shift,
                _ => return None,
            };
            if std::mem::replace(slot, true) {
                return None;
            }
        }
        Some(Self {
            modifiers,
            code: code.to_owned(),
        })
    }

    /// The macOS virtual key code, where Mac keyboards have the key.
    #[cfg_attr(not(any(target_os = "macos", test)), expect(dead_code))]
    pub fn mac_keycode(&self) -> Option<u16> {
        KEYS.get(&self.code).copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_bare_key_and_a_chord() {
        let f9 = BookmarkKey::parse("F9").expect("F9");
        assert_eq!(f9.code, "F9");
        assert_eq!(f9.modifiers, Modifiers::default());
        assert_eq!(f9.mac_keycode(), Some(0x65));

        let chord = BookmarkKey::parse("Ctrl+Shift+KeyB").expect("a chord");
        assert_eq!(chord.code, "KeyB");
        assert_eq!(
            chord.modifiers,
            Modifiers {
                ctrl: true,
                alt: false,
                shift: true
            }
        );
        assert_eq!(chord.mac_keycode(), Some(0x0b));
    }

    #[test]
    fn refuses_what_settings_never_stores() {
        for stored in [
            "",
            "Ctrl",
            "Ctrl+",
            "F99",
            "b",
            "Escape",
            "KeyB+Ctrl",
            "Ctrl+Ctrl+KeyB",
            "Meta+KeyB",
        ] {
            assert_eq!(BookmarkKey::parse(stored), None, "{stored:?}");
        }
    }

    /// Every key Settings offers is one the shortcut parser reads, so the
    /// registered hotkey takes it wherever the keyboard tap can't.
    #[test]
    fn every_key_parses_as_a_shortcut() {
        use tauri_plugin_global_shortcut::Shortcut;
        for code in KEYS.keys() {
            assert!(code.parse::<Shortcut>().is_ok(), "{code}");
            assert!(
                format!("Ctrl+Alt+Shift+{code}").parse::<Shortcut>().is_ok(),
                "{code}"
            );
        }
    }

    #[test]
    fn mac_keyboards_lack_only_pc_keys() {
        let missing: Vec<&str> = KEYS
            .iter()
            .filter(|(_, mac)| mac.is_none())
            .map(|(code, _)| code.as_str())
            .collect();
        assert_eq!(
            missing,
            [
                "F21",
                "F22",
                "F23",
                "F24",
                "Pause",
                "PrintScreen",
                "ScrollLock"
            ]
        );
    }
}
