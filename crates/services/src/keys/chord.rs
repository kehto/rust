use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::str::FromStr;

/// Keyboard state supplied by a native key listener or translated from `keys.forward`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyEvent {
    /// Logical key name or character.
    pub key: String,
    /// Physical key location.
    pub code: String,
    /// Control modifier.
    pub ctrl_key: bool,
    /// Alternate modifier.
    pub alt_key: bool,
    /// Shift modifier.
    pub shift_key: bool,
    /// Command or platform meta modifier.
    pub meta_key: bool,
    /// Auto-repeat events never fire a bound action.
    #[serde(default)]
    pub repeat: bool,
}

impl HostKeyEvent {
    pub(super) fn forwarded(msg: &Value) -> Option<Self> {
        Some(Self {
            key: msg["key"].as_str()?.into(),
            code: msg["code"].as_str()?.into(),
            ctrl_key: msg["ctrl"].as_bool()?,
            alt_key: msg["alt"].as_bool()?,
            shift_key: msg["shift"].as_bool()?,
            meta_key: msg["meta"].as_bool()?,
            repeat: false,
        })
    }

    pub(super) fn chord(&self) -> KeyChord {
        KeyChord {
            ctrl: self.ctrl_key,
            alt: self.alt_key,
            shift: self.shift_key,
            meta: self.meta_key,
            key: canonical_key(&self.key),
        }
    }
}

/// A parsed combination. Display uses the NAP-KEYS wire modifier order.
///
/// ```
/// use kehto_services::KeyChord;
/// let chord = "cmd+shift+ctrl+alt+k".parse::<KeyChord>().unwrap();
/// assert_eq!(chord.to_string(), "Alt+Ctrl+Shift+Meta+K");
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyChord {
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    key: String,
}

fn canonical_key(key: &str) -> String {
    if key.encode_utf16().count() == 1 {
        key.to_uppercase()
    } else {
        key.into()
    }
}

impl FromStr for KeyChord {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        if value.is_empty() {
            return Err("empty chord".into());
        }
        let mut chord = Self::default();
        let mut parts = value.split('+');
        let key = parts.next_back().unwrap_or_default().trim();
        if key.is_empty() {
            return Err(format!("empty key in chord: {value}"));
        }
        for part in parts {
            match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => chord.ctrl = true,
                "alt" | "option" => chord.alt = true,
                "shift" => chord.shift = true,
                "meta" | "cmd" | "command" | "win" | "super" => chord.meta = true,
                "" => continue,
                _ => return Err(format!("unknown modifier: {part}")),
            }
        }
        chord.key = canonical_key(key);
        Ok(chord)
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (active, modifier) in [
            (self.alt, "Alt+"),
            (self.ctrl, "Ctrl+"),
            (self.shift, "Shift+"),
            (self.meta, "Meta+"),
        ] {
            if active {
                out.write_str(modifier)?;
            }
        }
        out.write_str(&self.key)
    }
}

impl KeyChord {
    /// Focus navigation, dialog dismissal and browser shortcuts are unavailable.
    pub fn is_reserved(&self) -> bool {
        matches!(self.key.as_str(), "Tab" | "Escape")
            || ((self.ctrl || self.meta)
                && !self.alt
                && matches!(self.key.as_str(), "L" | "N" | "R" | "T" | "W"))
            || (self.alt
                && !self.ctrl
                && !self.meta
                && matches!(self.key.as_str(), "ArrowLeft" | "ArrowRight"))
    }
}
