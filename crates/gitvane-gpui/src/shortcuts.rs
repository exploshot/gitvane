use std::collections::BTreeMap;

use gpui::{App, KeyBinding, SharedString, actions};
use shared_errors::{Error, Result};

use crate::copy;

actions!(gitvane, [OpenShortcuts]);

pub const OPEN_SHORTCUTS_ID: &str = "workspace-open-shortcuts";

const PRIMARY: &str = "Mod";
const ALT: &str = "Alt";
const SHIFT: &str = "Shift";
const CHORD_SEPARATOR: char = '+';
const KEY_PREFIX: &str = "Key";
const DIGIT_PREFIX: &str = "Digit";
const FUNCTION_PREFIX: &str = "F";
const NAMED_KEYS: &[(&str, &str)] = &[
    ("Slash", "/"),
    ("Comma", ","),
    ("Equal", "="),
    ("Minus", "-"),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("ArrowUp", "up"),
    ("ArrowDown", "down"),
    ("ArrowLeft", "left"),
    ("ArrowRight", "right"),
    ("Enter", "enter"),
    ("Escape", "escape"),
    ("Tab", "tab"),
    ("Space", "space"),
    ("Backspace", "backspace"),
    ("Delete", "delete"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") { Self::Mac } else { Self::Other }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub primary: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: SharedString,
}

fn invalid_chord() -> Error {
    Error::Validation { reason: copy::SHORTCUTS_INVALID_CHORD.to_owned() }
}

fn key_name(code: &str) -> Option<String> {
    if let Some((_, name)) = NAMED_KEYS.iter().find(|(named, _)| *named == code) {
        return Some((*name).to_owned());
    }
    if let Some(letter) = code.strip_prefix(KEY_PREFIX) {
        return (letter.len() == 1 && letter.chars().all(|c| c.is_ascii_uppercase()))
            .then(|| letter.to_ascii_lowercase());
    }
    if let Some(digit) = code.strip_prefix(DIGIT_PREFIX) {
        return (digit.len() == 1 && digit.chars().all(|c| c.is_ascii_digit()))
            .then(|| digit.to_owned());
    }
    let number = code.strip_prefix(FUNCTION_PREFIX)?;
    (!number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        .then(|| code.to_ascii_lowercase())
}

fn display_key(key: &str) -> String {
    let mut characters = key.chars();
    match characters.next() {
        Some(first) if key.chars().count() == 1 => first.to_uppercase().collect(),
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

impl Chord {
    pub fn parse(text: &str) -> Result<Self> {
        let mut parts = text.split(CHORD_SEPARATOR).collect::<Vec<_>>();
        let code = parts.pop().ok_or_else(invalid_chord)?;
        let key = key_name(code).ok_or_else(invalid_chord)?;
        let mut chord = Self { primary: false, alt: false, shift: false, key: key.into() };
        for modifier in parts {
            let flag = match modifier {
                PRIMARY => &mut chord.primary,
                ALT => &mut chord.alt,
                SHIFT => &mut chord.shift,
                _ => return Err(invalid_chord()),
            };
            *flag = true;
        }
        Ok(chord)
    }

    pub fn keystroke(&self, platform: Platform) -> String {
        let primary = if platform == Platform::Mac { "cmd-" } else { "ctrl-" };
        format!(
            "{}{}{}{}",
            if self.primary { primary } else { "" },
            if self.alt { "alt-" } else { "" },
            if self.shift { "shift-" } else { "" },
            self.key
        )
    }

    pub fn label(&self, platform: Platform) -> SharedString {
        let key = display_key(&self.key);
        let text = match platform {
            Platform::Mac => format!(
                "{}{}{}{}",
                if self.alt { "⌥" } else { "" },
                if self.shift { "⇧" } else { "" },
                if self.primary { "⌘" } else { "" },
                key
            ),
            Platform::Other => [
                self.primary.then_some("Ctrl"),
                self.alt.then_some("Alt"),
                self.shift.then_some("Shift"),
                Some(key.as_str()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("+"),
        };
        text.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutEntry {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub chord: Chord,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRegistry {
    platform: Platform,
    open_shortcuts: ShortcutEntry,
}

impl ShortcutRegistry {
    pub fn defaults(platform: Platform) -> Self {
        let chord =
            Chord { primary: true, alt: false, shift: false, key: SharedString::new_static("/") };
        Self { platform, open_shortcuts: Self::open_entry(chord) }
    }

    pub fn with_overrides(
        platform: Platform,
        overrides: &BTreeMap<String, String>,
    ) -> Result<Self> {
        let mut registry = Self::defaults(platform);
        if let Some(text) = overrides.get(OPEN_SHORTCUTS_ID) {
            registry.open_shortcuts = Self::open_entry(Chord::parse(text)?);
        }
        Ok(registry)
    }

    fn open_entry(chord: Chord) -> ShortcutEntry {
        ShortcutEntry {
            id: OPEN_SHORTCUTS_ID,
            group: copy::SHORTCUT_GROUP_WORKSPACE,
            label: copy::SHORTCUT_OPEN_LABEL,
            chord,
        }
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn entries(&self) -> Vec<&ShortcutEntry> {
        vec![&self.open_shortcuts]
    }

    pub fn open_shortcuts_label(&self) -> SharedString {
        self.open_shortcuts.chord.label(self.platform)
    }

    pub fn bind(&self, cx: &mut App) {
        let keystroke = self.open_shortcuts.chord.keystroke(self.platform);
        cx.bind_keys([KeyBinding::new(&keystroke, OpenShortcuts, None)]);
    }
}
