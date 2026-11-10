use std::collections::BTreeMap;

use gpui::{Action, App, KeyBinding, Keystroke, SharedString, actions};
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::durable::{
    KEYBOARD_CHORD_SEPARATOR, KEYBOARD_MODIFIER_ALT, KEYBOARD_MODIFIER_PRIMARY,
    KEYBOARD_MODIFIER_SHIFT, KEYBOARD_UNBOUND, KeyboardSettings, keyboard_key_code,
    keyboard_key_name, valid_keyboard_chord,
};

use crate::copy;

actions!(gitvane, [OpenShortcuts, RefreshRepositories]);

pub const OPEN_SHORTCUTS_ID: &str = "workspace-open-shortcuts";
pub const REFRESH_REPOSITORY_ID: &str = "repo-refresh";

const MAC_PRIMARY_KEYSTROKE: &str = "cmd-";
const OTHER_PRIMARY_KEYSTROKE: &str = "ctrl-";
const ALT_KEYSTROKE: &str = "alt-";
const SHIFT_KEYSTROKE: &str = "shift-";
const MAC_PRIMARY_GLYPH: &str = "⌘";
const MAC_ALT_GLYPH: &str = "⌥";
const MAC_SHIFT_GLYPH: &str = "⇧";
const OTHER_PRIMARY_LABEL: &str = "Ctrl";
const OTHER_ALT_LABEL: &str = "Alt";
const OTHER_SHIFT_LABEL: &str = "Shift";
const KEY_DISPLAY_OVERRIDES: &[(&str, &str)] =
    &[("up", "↑"), ("down", "↓"), ("left", "←"), ("right", "→")];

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

fn display_key(key: &str) -> SharedString {
    if let Some((_, glyph)) = KEY_DISPLAY_OVERRIDES.iter().find(|(named, _)| *named == key) {
        return SharedString::new_static(glyph);
    }
    key.chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .chain(key.chars().skip(1))
        .collect::<String>()
        .into()
}

impl Chord {
    const fn fixed(primary: bool, alt: bool, shift: bool, key: &'static str) -> Self {
        Self { primary, alt, shift, key: SharedString::new_static(key) }
    }

    pub fn parse(text: &str) -> Result<Self> {
        if !valid_keyboard_chord(text) {
            return Err(invalid_chord());
        }
        let mut parts = text.split(KEYBOARD_CHORD_SEPARATOR).collect::<Vec<_>>();
        let code = parts.pop().ok_or_else(invalid_chord)?;
        let key = keyboard_key_name(code).ok_or_else(invalid_chord)?;
        Ok(Self {
            primary: parts.contains(&KEYBOARD_MODIFIER_PRIMARY),
            alt: parts.contains(&KEYBOARD_MODIFIER_ALT),
            shift: parts.contains(&KEYBOARD_MODIFIER_SHIFT),
            key: key.into(),
        })
    }

    pub fn from_keystroke(keystroke: &Keystroke, platform: Platform) -> Result<Self> {
        let modifiers = &keystroke.modifiers;
        let primary = match platform {
            Platform::Mac => modifiers.platform,
            Platform::Other => modifiers.control,
        };
        let chord = Self {
            primary,
            alt: modifiers.alt,
            shift: modifiers.shift,
            key: keystroke.key.clone().into(),
        };
        chord.setting_text().map(|_| chord)
    }

    pub fn setting_text(&self) -> Result<String> {
        let code = keyboard_key_code(&self.key).ok_or_else(invalid_chord)?;
        Ok([
            self.primary.then_some(KEYBOARD_MODIFIER_PRIMARY),
            self.alt.then_some(KEYBOARD_MODIFIER_ALT),
            self.shift.then_some(KEYBOARD_MODIFIER_SHIFT),
            Some(code.as_str()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(&KEYBOARD_CHORD_SEPARATOR.to_string()))
    }

    pub fn keystroke(&self, platform: Platform) -> String {
        let primary = match platform {
            Platform::Mac => MAC_PRIMARY_KEYSTROKE,
            Platform::Other => OTHER_PRIMARY_KEYSTROKE,
        };
        [
            self.primary.then_some(primary),
            self.alt.then_some(ALT_KEYSTROKE),
            self.shift.then_some(SHIFT_KEYSTROKE),
            Some(&*self.key),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn tokens(&self, platform: Platform) -> Vec<SharedString> {
        let (primary, alt, shift) = match platform {
            Platform::Mac => (MAC_PRIMARY_GLYPH, MAC_ALT_GLYPH, MAC_SHIFT_GLYPH),
            Platform::Other => (OTHER_PRIMARY_LABEL, OTHER_ALT_LABEL, OTHER_SHIFT_LABEL),
        };
        [
            self.primary.then(|| SharedString::new_static(primary)),
            self.alt.then(|| SharedString::new_static(alt)),
            self.shift.then(|| SharedString::new_static(shift)),
            Some(display_key(&self.key)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn label(&self, platform: Platform) -> SharedString {
        self.tokens(platform).iter().map(ToString::to_string).collect::<String>().into()
    }
}

struct ShortcutSpec {
    id: &'static str,
    group: &'static str,
    label: &'static str,
    default: Chord,
    action: fn() -> Box<dyn Action>,
}

fn open_shortcuts_action() -> Box<dyn Action> {
    Box::new(OpenShortcuts)
}

fn refresh_repositories_action() -> Box<dyn Action> {
    Box::new(RefreshRepositories)
}

static SPECS: [ShortcutSpec; 2] = [
    ShortcutSpec {
        id: OPEN_SHORTCUTS_ID,
        group: copy::SHORTCUT_GROUP_WORKSPACE,
        label: copy::SHORTCUT_OPEN_LABEL,
        default: Chord::fixed(true, false, false, "/"),
        action: open_shortcuts_action,
    },
    ShortcutSpec {
        id: REFRESH_REPOSITORY_ID,
        group: copy::SHORTCUT_GROUP_REPO_ACTIONS,
        label: copy::SHORTCUT_REFRESH_LABEL,
        default: Chord::fixed(true, false, false, "r"),
        action: refresh_repositories_action,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rebinding {
    Record(Chord),
    Reset,
    Clear,
}

#[derive(Debug, Clone)]
pub struct ShortcutEntry {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub chord: Option<Chord>,
    action: fn() -> Box<dyn Action>,
}

impl ShortcutEntry {
    fn from_spec(spec: &ShortcutSpec, chord: Option<Chord>) -> Self {
        Self { id: spec.id, group: spec.group, label: spec.label, chord, action: spec.action }
    }

    pub fn tokens(&self, platform: Platform) -> Vec<SharedString> {
        self.chord.iter().flat_map(|chord| chord.tokens(platform)).collect()
    }

    fn matches(&self, term: &str) -> bool {
        term.is_empty()
            || self.label.to_lowercase().contains(term)
            || self.group.to_lowercase().contains(term)
    }
}

#[derive(Debug, Clone)]
pub struct ShortcutRegistry {
    platform: Platform,
    entries: Vec<ShortcutEntry>,
}

impl ShortcutRegistry {
    pub fn defaults(platform: Platform) -> Self {
        let entries = SPECS
            .iter()
            .map(|spec| ShortcutEntry::from_spec(spec, Some(spec.default.clone())))
            .collect();
        Self { platform, entries }
    }

    pub fn with_overrides(platform: Platform, settings: &KeyboardSettings) -> Result<Self> {
        settings.validate()?;
        let saved = settings
            .bindings
            .iter()
            .map(|(id, text)| {
                let chord = (text != KEYBOARD_UNBOUND).then(|| Chord::parse(text)).transpose()?;
                Ok((id.as_str(), chord))
            })
            .collect::<Result<Vec<_>>>()?;
        let entries = SPECS
            .iter()
            .map(|spec| {
                let own = saved.iter().find(|(id, _)| *id == spec.id).map(|(_, chord)| chord);
                let collides = saved.iter().any(|(_, chord)| chord.as_ref() == Some(&spec.default));
                let chord = match own {
                    Some(chord) => chord.clone(),
                    None if collides => None,
                    None => Some(spec.default.clone()),
                };
                ShortcutEntry::from_spec(spec, chord)
            })
            .collect();
        Ok(Self { platform, entries })
    }

    pub fn rebind(
        &self,
        saved: &BTreeMap<String, String>,
        id: &'static str,
        rebinding: Rebinding,
    ) -> Result<BTreeMap<String, String>> {
        let spec = SPECS
            .iter()
            .find(|spec| spec.id == id)
            .ok_or(Error::SettingsEdit { key: id, reason: SettingsEditRejection::UnknownKey })?;
        let chord = match &rebinding {
            Rebinding::Record(chord) => Some(chord.clone()),
            Rebinding::Reset => Some(spec.default.clone()),
            Rebinding::Clear => None,
        };
        let taken = chord.as_ref().is_some_and(|chord| {
            self.entries.iter().any(|entry| entry.id != id && entry.chord.as_ref() == Some(chord))
        });
        if taken {
            return Err(Error::SettingsEdit {
                key: id,
                reason: SettingsEditRejection::ChordConflict,
            });
        }
        let mut bindings = saved.clone();
        match rebinding {
            Rebinding::Record(chord) => {
                bindings.insert(id.to_owned(), chord.setting_text()?);
            }
            Rebinding::Reset => {
                bindings.remove(id);
            }
            Rebinding::Clear => {
                bindings.insert(id.to_owned(), KEYBOARD_UNBOUND.to_owned());
            }
        }
        Ok(bindings)
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn entries(&self) -> &[ShortcutEntry] {
        &self.entries
    }

    pub fn sections(&self, query: &str) -> Vec<(&'static str, Vec<&ShortcutEntry>)> {
        let term = query.trim().to_lowercase();
        copy::SHORTCUT_GROUP_ORDER
            .iter()
            .map(|group| {
                let rows = self
                    .entries
                    .iter()
                    .filter(|entry| entry.group == *group && entry.matches(&term))
                    .collect::<Vec<_>>();
                (*group, rows)
            })
            .filter(|(_, rows)| !rows.is_empty())
            .collect()
    }

    pub fn open_shortcuts_label(&self) -> SharedString {
        self.entries
            .iter()
            .filter(|entry| entry.id == OPEN_SHORTCUTS_ID)
            .filter_map(|entry| entry.chord.as_ref())
            .map(|chord| chord.label(self.platform).to_string())
            .collect::<String>()
            .into()
    }

    pub fn bindings(&self, cx: &App) -> Result<Vec<KeyBinding>> {
        self.entries
            .iter()
            .filter_map(|entry| entry.chord.as_ref().map(|chord| (entry, chord)))
            .map(|(entry, chord)| {
                let keystroke = chord.keystroke(self.platform);
                KeyBinding::load(&keystroke, (entry.action)(), None, false, None, cx)
                    .map_err(|error| Error::Validation { reason: error.to_string() })
            })
            .collect()
    }

    pub fn bind(&self, cx: &mut App) -> Result<()> {
        cx.bind_keys(self.bindings(cx)?);
        Ok(())
    }
}
