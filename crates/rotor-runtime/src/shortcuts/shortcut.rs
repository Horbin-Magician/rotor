use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    str::FromStr,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Modifier {
    Control,
    Shift,
    Alt,
    Platform,
}

impl Modifier {
    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Self::Control),
            "shift" => Some(Self::Shift),
            "alt" | "option" => Some(Self::Alt),
            "cmd" | "command" | "super" | "win" | "meta" => Some(Self::Platform),
            "cmdorctrl" | "cmdorcontrol" | "commandorctrl" | "commandorcontrol" => {
                Some(if cfg!(target_os = "macos") {
                    Self::Platform
                } else {
                    Self::Control
                })
            }
            _ => None,
        }
    }
}

impl fmt::Display for Modifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Control => "Ctrl",
            Self::Shift => "Shift",
            Self::Alt => "Alt",
            Self::Platform => "Super",
        })
    }
}

/// A shortcut is a chord, two consecutive chords, or one or two isolated
/// presses of the same modifier. Spaces separate presses and '+' joins keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Shortcut {
    Chord(HotKey),
    Sequence(HotKey, HotKey),
    Tap(Modifier),
    DoubleTap(Modifier),
}

impl Shortcut {
    /// Format the same platform names for settings, menus and conflict errors.
    /// The configuration format is kept separate in Display.
    pub fn label(self) -> String {
        let platform = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Win"
        };
        let label = |key: HotKey| {
            let mut parts = Vec::new();
            for (flag, name) in [
                (Modifiers::META, platform),
                (Modifiers::CONTROL, "Ctrl"),
                (Modifiers::ALT, "Alt"),
                (Modifiers::SHIFT, "Shift"),
            ] {
                if key.mods.contains(flag) {
                    parts.push(name);
                }
            }
            let code = key.key.to_string();
            parts.push(
                code.strip_prefix("Key")
                    .or_else(|| code.strip_prefix("Digit"))
                    .unwrap_or(&code),
            );
            parts.join("+")
        };
        match self {
            Shortcut::Chord(key) => label(key),
            Shortcut::Sequence(first, second) => format!("{} → {}", label(first), label(second)),
            Shortcut::Tap(modifier) | Shortcut::DoubleTap(modifier) => {
                let name = match modifier {
                    Modifier::Platform => platform.to_owned(),
                    _ => modifier.to_string(),
                };
                if matches!(self, Shortcut::DoubleTap(_)) {
                    format!("{name} ×2")
                } else {
                    name
                }
            }
        }
    }

    pub(crate) fn tap_modifier(self) -> Option<Modifier> {
        match self {
            Self::Tap(key) | Self::DoubleTap(key) => Some(key),
            _ => None,
        }
    }

    /// Only the first chord is reserved globally by the development build.
    pub fn effective(self, development: bool) -> Self {
        if !development {
            return self;
        }
        let with_alt = |key: HotKey| HotKey::new(Some(key.mods | Modifiers::ALT), key.key);
        match self {
            Self::Chord(key) => Self::Chord(with_alt(key)),
            Self::Sequence(first, second) => Self::Sequence(with_alt(first), second),
            Self::Tap(_) | Self::DoubleTap(_) => self,
        }
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Keep the profile spelling and modifier order stable. global-hotkey
        // now formats the platform modifier as "meta" instead of "super".
        fn chord(f: &mut fmt::Formatter<'_>, key: &HotKey) -> fmt::Result {
            for (flag, name) in [
                (Modifiers::SHIFT, "shift+"),
                (Modifiers::CONTROL, "control+"),
                (Modifiers::ALT, "alt+"),
                (Modifiers::META, "super+"),
            ] {
                if key.mods.contains(flag) {
                    f.write_str(name)?;
                }
            }
            write!(f, "{}", key.key)
        }
        match self {
            Self::Chord(key) => chord(f, key),
            Self::Sequence(first, second) => {
                chord(f, first)?;
                f.write_str(" ")?;
                chord(f, second)
            }
            Self::Tap(modifier) => write!(f, "{modifier}"),
            Self::DoubleTap(modifier) => write!(f, "{modifier} {modifier}"),
        }
    }
}

impl FromStr for Shortcut {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        // Existing profiles may put spaces around '+'. Remove those before
        // treating any remaining whitespace as a separator between presses.
        let compact = value
            .split('+')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("+");
        let mut parts = compact.split_whitespace();
        let first = parts.next().ok_or("A shortcut cannot be empty")?;
        let second = parts.next();
        if parts.next().is_some() {
            return Err("A shortcut can contain at most two presses".into());
        }
        if let Some(modifier) = Modifier::parse(first) {
            return match second {
                None => Ok(Self::Tap(modifier)),
                Some(key) if Modifier::parse(key) == Some(modifier) => {
                    Ok(Self::DoubleTap(modifier))
                }
                _ => Err("A modifier can only be repeated with the same modifier".into()),
            };
        }
        let first = parse_chord(first)?;
        match second {
            None => Ok(Self::Chord(first)),
            Some(second) => Ok(Self::Sequence(first, parse_chord(second)?)),
        }
    }
}

fn parse_chord(value: &str) -> Result<HotKey, String> {
    // Accept the platform names used in labels as well as HotKey's aliases.
    let parts = value
        .split('+')
        .map(|part| {
            if part.eq_ignore_ascii_case("win") || part.eq_ignore_ascii_case("meta") {
                "Super"
            } else {
                part
            }
        })
        .collect::<Vec<_>>();
    let chord = parts
        .join("+")
        .parse::<HotKey>()
        .map_err(|_| format!("Invalid key combination “{value}”"))?;
    // The parser recognizes Fn, but neither the recorder nor the native
    // shortcut backend can register it as a key.
    if matches!(chord.key, Code::Fn | Code::FnLock) {
        return Err(format!("Invalid key combination “{value}”"));
    }
    if chord.mods.bits().count_ones() as usize + 1 != parts.len() {
        return Err(format!("Repeated modifier in “{value}”"));
    }
    Ok(chord)
}

/// Multiple sequences may share a prefix, but a complete shortcut at that
/// prefix would fire before the second press could be recognized.
#[derive(Default)]
pub(crate) struct ShortcutSet {
    complete: HashSet<Shortcut>,
    prefixes: HashMap<Shortcut, Shortcut>,
}

impl ShortcutSet {
    pub(crate) fn insert(&mut self, key: Shortcut) -> Result<(), Shortcut> {
        if let Some(existing) = self.prefixes.get(&key) {
            return Err(*existing);
        }
        let prefix = match key {
            Shortcut::Sequence(first, _) => Some(Shortcut::Chord(first)),
            Shortcut::DoubleTap(modifier) => Some(Shortcut::Tap(modifier)),
            _ => None,
        };
        if let Some(prefix) = prefix {
            if self.complete.contains(&prefix) {
                return Err(prefix);
            }
            self.prefixes.entry(prefix).or_insert(key);
        }
        if !self.complete.insert(key) {
            return Err(key);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_aliases_and_spacing_round_trip() {
        for (raw, canonical) in [
            (" ctrl ", "Ctrl"),
            ("Control  CTRL", "Ctrl Ctrl"),
            ("OPTION Alt", "Alt Alt"),
            ("Win Cmd", "Super Super"),
            ("Meta", "Super"),
            ("SHIFT", "Shift"),
            ("Cmd + Shift + S", "shift+super+KeyS"),
            ("Win+Space", "super+Space"),
            ("Meta+K Cmd+Shift+S", "super+KeyK shift+super+KeyS"),
            ("Ctrl + K   Control + s", "control+KeyK control+KeyS"),
            ("ctrl+, alt+.", "control+Comma alt+Period"),
            ("F24 F24", "F24 F24"),
            ("g g", "KeyG KeyG"),
            ("ESC", "Escape"),
        ] {
            let key: Shortcut = raw.parse().unwrap();
            assert_eq!(key.to_string(), canonical, "{raw}");
            assert_eq!(key, canonical.parse().unwrap());
        }
    }

    #[test]
    fn malformed_sequences_and_partial_chords_cannot_be_saved() {
        for value in [
            "",
            "   ",
            "+",
            "Ctrl+",
            "Ctrl + +K",
            "Ctrl+Ctrl+K",
            "Ctrl+Shift",
            "Shift Ctrl",
            "Ctrl Ctrl+K",
            "F2 Ctrl",
            "Ctrl+K Ctrl+",
            "A B C",
            "Ctrl Ctrl Ctrl",
            "Ctrl+Z+B",
            "Ctrl+Unknown",
            "Fn",
            "Fn Fn",
            "Ctrl+Fn",
            "FnLock",
        ] {
            assert!(value.parse::<Shortcut>().is_err(), "{value}");
        }
    }

    #[test]
    fn development_alters_only_the_leading_chord() {
        for (raw, effective) in [
            ("Ctrl+K", "Ctrl+Alt+K"),
            ("Ctrl+K Ctrl+S", "Ctrl+Alt+K Ctrl+S"),
            ("Alt+K Alt+K", "Alt+K Alt+K"),
            ("Ctrl Ctrl", "Ctrl Ctrl"),
            ("Option", "Alt"),
        ] {
            let key: Shortcut = raw.parse().unwrap();
            assert_eq!(key.effective(false), key);
            assert_eq!(key.effective(true), effective.parse().unwrap());
        }
    }

    #[test]
    fn conflicts_are_symmetric_and_allow_shared_sequence_leaders() {
        for (first, second) in [
            ("Ctrl", "Control Ctrl"),
            ("Shift Shift", "SHIFT SHIFT"),
            ("Ctrl+K", "control+KeyK S"),
            ("Command+K S", "Super+K KeyS"),
            ("Escape", "esc"),
        ] {
            for (a, b) in [(first, second), (second, first)] {
                let mut keys = ShortcutSet::default();
                let key = a.parse().unwrap();
                keys.insert(key).unwrap();
                assert_eq!(keys.insert(b.parse().unwrap()), Err(key));
            }
        }
        let mut keys = ShortcutSet::default();
        for value in ["Ctrl", "Ctrl+K Ctrl+S", "Ctrl+K Ctrl+T", "Ctrl+S", "S"] {
            keys.insert(value.parse().unwrap()).unwrap();
        }
    }
}
