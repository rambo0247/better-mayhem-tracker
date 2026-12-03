//! The bookmark key as Settings stores it: any of Ctrl, Alt and Shift, then
//! one key, joined by "+", as in "F9" or "Ctrl+Shift+KeyB". Keys go by the
//! names the web's `KeyboardEvent.code` gives them, which the global shortcut
//! parser reads too. `bookmark-keys.json` lists the keys Settings takes, each
//! with its macOS virtual key code, or null for a key Mac keyboards lack.
//! On Windows a key goes by its scan code, which names the same physical key
//! `KeyboardEvent.code` does, whatever the layout or Num Lock.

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
    pub fn mac_keycode(&self) -> Option<u16> {
        KEYS.get(&self.code).copied().flatten()
    }

    /// The scan code a Windows keyboard hook reports for the key, with
    /// [`EXTENDED`] set for the keys that carry the extended flag.
    pub fn windows_scan(&self) -> Option<u16> {
        windows_scan(&self.code)
    }
}

/// Marks an extended key's scan code: the arrows and the navigation block,
/// which share their codes with the number pad's keys, and a few more.
pub const EXTENDED: u16 = 0xE000;

/// Scan code set 1, as `KBDLLHOOKSTRUCT` has it.
fn windows_scan(code: &str) -> Option<u16> {
    const LETTERS: [(char, u16); 26] = [
        ('A', 0x1E),
        ('B', 0x30),
        ('C', 0x2E),
        ('D', 0x20),
        ('E', 0x12),
        ('F', 0x21),
        ('G', 0x22),
        ('H', 0x23),
        ('I', 0x17),
        ('J', 0x24),
        ('K', 0x25),
        ('L', 0x26),
        ('M', 0x32),
        ('N', 0x31),
        ('O', 0x18),
        ('P', 0x19),
        ('Q', 0x10),
        ('R', 0x13),
        ('S', 0x1F),
        ('T', 0x14),
        ('U', 0x16),
        ('V', 0x2F),
        ('W', 0x11),
        ('X', 0x2D),
        ('Y', 0x15),
        ('Z', 0x2C),
    ];
    if let Some(letter) = code.strip_prefix("Key") {
        let mut chars = letter.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        return LETTERS.iter().find(|(l, _)| *l == c).map(|(_, scan)| *scan);
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        let n: u16 = digit.parse().ok().filter(|n| *n <= 9)?;
        // 1 to 9 run from 0x02, and 0 comes after 9
        return Some(if n == 0 { 0x0B } else { 0x01 + n });
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        return match n {
            1..=10 => Some(0x3A + n),
            11 => Some(0x57),
            12 => Some(0x58),
            13..=23 => Some(0x64 + n - 13),
            24 => Some(0x76),
            _ => None,
        };
    }
    Some(match code {
        "Numpad0" => 0x52,
        "Numpad1" => 0x4F,
        "Numpad2" => 0x50,
        "Numpad3" => 0x51,
        "Numpad4" => 0x4B,
        "Numpad5" => 0x4C,
        "Numpad6" => 0x4D,
        "Numpad7" => 0x47,
        "Numpad8" => 0x48,
        "Numpad9" => 0x49,
        "NumpadAdd" => 0x4E,
        "NumpadSubtract" => 0x4A,
        "NumpadMultiply" => 0x37,
        "NumpadDivide" => EXTENDED | 0x35,
        "NumpadDecimal" => 0x53,
        "NumpadEnter" => EXTENDED | 0x1C,
        "NumpadEqual" => 0x59,
        "Backquote" => 0x29,
        "Minus" => 0x0C,
        "Equal" => 0x0D,
        "BracketLeft" => 0x1A,
        "BracketRight" => 0x1B,
        "Backslash" => 0x2B,
        "Semicolon" => 0x27,
        "Quote" => 0x28,
        "Comma" => 0x33,
        "Period" => 0x34,
        "Slash" => 0x35,
        "Space" => 0x39,
        "Tab" => 0x0F,
        "Enter" => 0x1C,
        "Backspace" => 0x0E,
        "Insert" => EXTENDED | 0x52,
        "Delete" => EXTENDED | 0x53,
        "Home" => EXTENDED | 0x47,
        "End" => EXTENDED | 0x4F,
        "PageUp" => EXTENDED | 0x49,
        "PageDown" => EXTENDED | 0x51,
        "ArrowUp" => EXTENDED | 0x48,
        "ArrowDown" => EXTENDED | 0x50,
        "ArrowLeft" => EXTENDED | 0x4B,
        "ArrowRight" => EXTENDED | 0x4D,
        // Pause comes as Num Lock's scan code without the extended flag
        "Pause" => 0x45,
        "ScrollLock" => 0x46,
        "PrintScreen" => EXTENDED | 0x37,
        _ => return None,
    })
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

    /// Each key Settings offers is one physical key on Windows, so a hook
    /// can match it, and no two keys share one.
    #[test]
    fn every_key_has_its_own_windows_scan_code() {
        let mut seen = std::collections::BTreeMap::new();
        for code in KEYS.keys() {
            let scan = windows_scan(code).unwrap_or_else(|| panic!("{code} has no scan code"));
            if let Some(other) = seen.insert(scan, code) {
                panic!("{code} and {other} share scan code {scan:#x}");
            }
        }
        // The number pad's 2 and the down arrow differ only by the extended flag
        assert_eq!(windows_scan("Numpad2"), Some(0x50));
        assert_eq!(windows_scan("ArrowDown"), Some(EXTENDED | 0x50));
        assert_eq!(windows_scan("KeyJ"), Some(0x24));
        assert_eq!(windows_scan("Digit0"), Some(0x0B));
        assert_eq!(windows_scan("F9"), Some(0x43));
        assert_eq!(windows_scan("F13"), Some(0x64));
        assert_eq!(windows_scan("F24"), Some(0x76));
        assert_eq!(windows_scan("Keyb"), None);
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
