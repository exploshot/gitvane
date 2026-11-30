use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, SharedString, actions};
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::durable::{KEYBOARD_UNBOUND, KeyboardChord, KeyboardSettings};
use workspace_runtime::settings_document::BindingEdit;

use crate::copy;

actions!(
    gitvane,
    [
        OpenShortcuts,
        OpenCommandPalette,
        RefreshRepositories,
        FindInHistory,
        FetchRepository,
        PullRepository,
        PushRepository,
        CommitStaged,
        StageSelected,
        UnstageSelected,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        NewTab,
        CloseTab,
        MoveTabLeft,
        MoveTabRight,
        MoveCommitUp,
        MoveCommitDown,
        FocusNext,
        FocusPrev,
        OpenSettings,
        ShowRepository,
        ShowPullRequests,
        ShowAgents,
        ReviewNextFile,
        ReviewPreviousFile,
        ReviewShowFiles,
        ReviewShowConstellation,
        ReviewNextNode,
        ReviewPreviousNode,
        ReviewNextStack,
        ReviewPreviousStack,
        ReviewToggleNode,
        ReviewClosePane,
        ReviewZoomIn,
        ReviewZoomOut,
        ReviewFit,
        ReviewMarkRead,
        ReviewShortcutHelp,
        DiffPreviousHunk,
        DiffNextHunk,
        ToggleBlame,
        IssueStartWork,
        IssueOpenInProvider
    ]
);

pub const OPEN_SHORTCUTS_ID: &str = "workspace-open-shortcuts";
pub const OPEN_COMMAND_PALETTE_ID: &str = "navigation-open-command-palette";
pub const REFRESH_REPOSITORY_ID: &str = "repo-refresh";
pub const FIND_IN_HISTORY_ID: &str = "repo-find";
pub const FETCH_REPOSITORY_ID: &str = "repo-fetch";
pub const PULL_REPOSITORY_ID: &str = "repo-pull";
pub const PUSH_REPOSITORY_ID: &str = "repo-push";
pub const COMMIT_STAGED_ID: &str = "repo-commit";
pub const STAGE_SELECTED_ID: &str = "repo-stage-selected";
pub const UNSTAGE_SELECTED_ID: &str = "repo-unstage-selected";
pub const ZOOM_IN_ID: &str = "workspace-zoom-in";
pub const ZOOM_OUT_ID: &str = "workspace-zoom-out";
pub const ZOOM_RESET_ID: &str = "workspace-zoom-reset";
pub const NEW_TAB_ID: &str = "navigation-new-tab";
pub const CLOSE_TAB_ID: &str = "navigation-close-tab";
pub const MOVE_TAB_LEFT_ID: &str = "navigation-move-tab-left";
pub const MOVE_TAB_RIGHT_ID: &str = "navigation-move-tab-right";
pub const MOVE_COMMIT_UP_ID: &str = "repo-move-commit-up";
pub const MOVE_COMMIT_DOWN_ID: &str = "repo-move-commit-down";
pub const OPEN_SETTINGS_ID: &str = "workspace-open-settings";
pub const SHOW_REPOSITORY_ID: &str = "navigation-show-repository";
pub const SHOW_PULL_REQUESTS_ID: &str = "navigation-show-pull-requests";
pub const SHOW_AGENTS_ID: &str = "navigation-show-agents";
pub const REVIEW_NEXT_FILE_ID: &str = "review-next-file";
pub const REVIEW_PREVIOUS_FILE_ID: &str = "review-previous-file";
pub const REVIEW_SHOW_FILES_ID: &str = "review-show-files";
pub const REVIEW_SHOW_CONSTELLATION_ID: &str = "review-show-constellation";
pub const REVIEW_NEXT_NODE_ID: &str = "review-next-node";
pub const REVIEW_PREVIOUS_NODE_ID: &str = "review-previous-node";
pub const REVIEW_NEXT_STACK_ID: &str = "review-next-stack";
pub const REVIEW_PREVIOUS_STACK_ID: &str = "review-previous-stack";
pub const REVIEW_TOGGLE_NODE_ID: &str = "review-toggle-node";
pub const REVIEW_CLOSE_PANE_ID: &str = "review-close-pane";
pub const REVIEW_ZOOM_IN_ID: &str = "review-zoom-in";
pub const REVIEW_ZOOM_OUT_ID: &str = "review-zoom-out";
pub const REVIEW_FIT_ID: &str = "review-fit";
pub const REVIEW_MARK_READ_ID: &str = "review-mark-read";
pub const REVIEW_SHORTCUT_HELP_ID: &str = "review-shortcut-help";
pub const DIFF_PREVIOUS_HUNK_ID: &str = "diff-previous-hunk";
pub const DIFF_NEXT_HUNK_ID: &str = "diff-next-hunk";
pub const TOGGLE_BLAME_ID: &str = "toggle-blame";
pub const ISSUE_START_WORK_ID: &str = "issues-start-work";
pub const ISSUE_OPEN_IN_PROVIDER_ID: &str = "issues-open-in-provider";

pub const APP_SHELL_CONTEXT: &str = "AppShell";
pub const TEXT_FIELD_CONTEXT: &str = "TextField";
pub const TAB_OWNER_CONTEXT: &str = "TabOwner";
pub const TEXT_FIELD_TAB_OWNER_CONTEXT: &str = "TextField TabOwner";
pub const REPOSITORY_CONTEXT: &str = "RepositoryView";
pub const ISSUES_LIST_CONTEXT: &str = "IssuesList";
const ISSUES_LIST_SCOPE: &str = "IssuesList && !TextField";
const OUTSIDE_TEXT_FIELD: &str = "!TextField";
const FOCUS_TRAVERSAL_SCOPE: &str = "AppShell && !TabOwner";
const FOCUS_NEXT_KEYSTROKE: &str = "tab";
const FOCUS_PREV_KEYSTROKE: &str = "shift-tab";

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

fn parse_context(source: &str) -> Result<Rc<KeyBindingContextPredicate>> {
    KeyBindingContextPredicate::parse(source)
        .map(Rc::new)
        .map_err(|error| Error::Validation { reason: error.to_string() })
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
        let parsed = KeyboardChord::parse(text).ok_or_else(invalid_chord)?;
        Ok(Self {
            primary: parsed.primary,
            alt: parsed.alt,
            shift: parsed.shift,
            key: parsed.key.into(),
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
        KeyboardChord {
            primary: self.primary,
            alt: self.alt,
            shift: self.shift,
            key: self.key.to_string(),
        }
        .text()
        .ok_or_else(invalid_chord)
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
    aliases: &'static [Chord],
    context: Option<&'static str>,
    action: fn() -> Box<dyn Action>,
}

fn action_of<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

const fn spec(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    default: Chord,
    aliases: &'static [Chord],
    context: Option<&'static str>,
    action: fn() -> Box<dyn Action>,
) -> ShortcutSpec {
    ShortcutSpec { id, group, label, default, aliases, context, action }
}

static NO_ALIASES: [Chord; 0] = [];
static ZOOM_IN_ALIASES: [Chord; 4] = [
    Chord::fixed(true, false, false, "+"),
    Chord::fixed(true, false, true, "="),
    Chord::fixed(true, false, true, "+"),
    Chord::fixed(true, false, false, "add"),
];
static PALETTE_ALIASES: [Chord; 2] =
    [Chord::fixed(true, false, false, "k"), Chord::fixed(true, false, false, "p")];
static ZOOM_OUT_ALIASES: [Chord; 1] = [Chord::fixed(true, false, false, "subtract")];
static STAGE_ALIASES: [Chord; 1] = [Chord::fixed(false, false, false, "=")];

static ISSUE_START_WORK_ALIASES: [Chord; 1] = [Chord::fixed(false, false, true, "s")];
static ISSUE_OPEN_ALIASES: [Chord; 1] = [Chord::fixed(false, false, true, "o")];

static REVIEW_NEXT_NODE_ALIASES: [Chord; 1] = [Chord::fixed(false, false, false, "n")];
static REVIEW_FIT_ALIASES: [Chord; 1] = [Chord::fixed(false, false, false, "f")];

static SPECS: [ShortcutSpec; 43] = [
    spec(
        OPEN_COMMAND_PALETTE_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::SHORTCUT_PALETTE_LABEL,
        Chord::fixed(true, false, true, "p"),
        &PALETTE_ALIASES,
        None,
        action_of::<OpenCommandPalette>,
    ),
    spec(
        NEW_TAB_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::TAB_NEW,
        Chord::fixed(true, false, false, "t"),
        &NO_ALIASES,
        None,
        action_of::<NewTab>,
    ),
    spec(
        CLOSE_TAB_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::SHORTCUT_CLOSE_TAB_LABEL,
        Chord::fixed(true, false, false, "w"),
        &NO_ALIASES,
        None,
        action_of::<CloseTab>,
    ),
    spec(
        MOVE_TAB_LEFT_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::SHORTCUT_MOVE_TAB_LEFT_LABEL,
        Chord::fixed(false, true, false, "left"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<MoveTabLeft>,
    ),
    spec(
        MOVE_TAB_RIGHT_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::SHORTCUT_MOVE_TAB_RIGHT_LABEL,
        Chord::fixed(false, true, false, "right"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<MoveTabRight>,
    ),
    spec(
        SHOW_REPOSITORY_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::PALETTE_ACTION_REPOSITORY,
        Chord::fixed(false, true, false, "2"),
        &NO_ALIASES,
        None,
        action_of::<ShowRepository>,
    ),
    spec(
        SHOW_PULL_REQUESTS_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::PALETTE_ACTION_PULL_REQUESTS,
        Chord::fixed(false, true, false, "3"),
        &NO_ALIASES,
        None,
        action_of::<ShowPullRequests>,
    ),
    spec(
        SHOW_AGENTS_ID,
        copy::SHORTCUT_GROUP_NAVIGATION,
        copy::SHORTCUT_SHOW_AGENTS_LABEL,
        Chord::fixed(false, true, false, "4"),
        &NO_ALIASES,
        None,
        action_of::<ShowAgents>,
    ),
    spec(
        OPEN_SETTINGS_ID,
        copy::SHORTCUT_GROUP_WORKSPACE,
        copy::PALETTE_ACTION_SETTINGS,
        Chord::fixed(true, false, false, ","),
        &NO_ALIASES,
        None,
        action_of::<OpenSettings>,
    ),
    spec(
        OPEN_SHORTCUTS_ID,
        copy::SHORTCUT_GROUP_WORKSPACE,
        copy::SHORTCUT_OPEN_LABEL,
        Chord::fixed(true, false, false, "/"),
        &NO_ALIASES,
        None,
        action_of::<OpenShortcuts>,
    ),
    spec(
        ZOOM_IN_ID,
        copy::SHORTCUT_GROUP_WORKSPACE,
        copy::SHORTCUT_ZOOM_IN_LABEL,
        Chord::fixed(true, false, false, "="),
        &ZOOM_IN_ALIASES,
        None,
        action_of::<ZoomIn>,
    ),
    spec(
        ZOOM_OUT_ID,
        copy::SHORTCUT_GROUP_WORKSPACE,
        copy::SHORTCUT_ZOOM_OUT_LABEL,
        Chord::fixed(true, false, false, "-"),
        &ZOOM_OUT_ALIASES,
        None,
        action_of::<ZoomOut>,
    ),
    spec(
        ZOOM_RESET_ID,
        copy::SHORTCUT_GROUP_WORKSPACE,
        copy::SHORTCUT_ZOOM_RESET_LABEL,
        Chord::fixed(true, false, false, "0"),
        &NO_ALIASES,
        None,
        action_of::<ZoomReset>,
    ),
    spec(
        STAGE_SELECTED_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_STAGE_LABEL,
        Chord::fixed(false, false, false, "+"),
        &STAGE_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<StageSelected>,
    ),
    spec(
        UNSTAGE_SELECTED_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_UNSTAGE_LABEL,
        Chord::fixed(false, false, false, "-"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<UnstageSelected>,
    ),
    spec(
        MOVE_COMMIT_UP_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_MOVE_COMMIT_UP_LABEL,
        Chord::fixed(false, true, false, "up"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<MoveCommitUp>,
    ),
    spec(
        MOVE_COMMIT_DOWN_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_MOVE_COMMIT_DOWN_LABEL,
        Chord::fixed(false, true, false, "down"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<MoveCommitDown>,
    ),
    spec(
        COMMIT_STAGED_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_COMMIT_LABEL,
        Chord::fixed(true, false, false, "enter"),
        &NO_ALIASES,
        None,
        action_of::<CommitStaged>,
    ),
    spec(
        FETCH_REPOSITORY_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_FETCH_LABEL,
        Chord::fixed(true, false, true, "f"),
        &NO_ALIASES,
        None,
        action_of::<FetchRepository>,
    ),
    spec(
        PULL_REPOSITORY_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_PULL_LABEL,
        Chord::fixed(true, false, true, "l"),
        &NO_ALIASES,
        None,
        action_of::<PullRepository>,
    ),
    spec(
        PUSH_REPOSITORY_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_PUSH_LABEL,
        Chord::fixed(true, true, false, "p"),
        &NO_ALIASES,
        None,
        action_of::<PushRepository>,
    ),
    spec(
        FIND_IN_HISTORY_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_FIND_LABEL,
        Chord::fixed(true, false, false, "f"),
        &NO_ALIASES,
        None,
        action_of::<FindInHistory>,
    ),
    spec(
        REFRESH_REPOSITORY_ID,
        copy::SHORTCUT_GROUP_REPO_ACTIONS,
        copy::SHORTCUT_REFRESH_LABEL,
        Chord::fixed(true, false, false, "r"),
        &NO_ALIASES,
        None,
        action_of::<RefreshRepositories>,
    ),
    spec(
        REVIEW_NEXT_FILE_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_NEXT_FILE_LABEL,
        Chord::fixed(false, false, false, "]"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewNextFile>,
    ),
    spec(
        REVIEW_PREVIOUS_FILE_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_PREVIOUS_FILE_LABEL,
        Chord::fixed(false, false, false, "["),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewPreviousFile>,
    ),
    spec(
        REVIEW_SHOW_FILES_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_SHOW_FILES_LABEL,
        Chord::fixed(false, false, false, "1"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewShowFiles>,
    ),
    spec(
        REVIEW_SHOW_CONSTELLATION_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_SHOW_CONSTELLATION_LABEL,
        Chord::fixed(false, false, false, "3"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewShowConstellation>,
    ),
    spec(
        REVIEW_NEXT_NODE_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_NEXT_NODE_LABEL,
        Chord::fixed(false, false, false, "j"),
        &REVIEW_NEXT_NODE_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewNextNode>,
    ),
    spec(
        REVIEW_PREVIOUS_NODE_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_PREVIOUS_NODE_LABEL,
        Chord::fixed(false, false, false, "k"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewPreviousNode>,
    ),
    spec(
        REVIEW_NEXT_STACK_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_NEXT_STACK_LABEL,
        Chord::fixed(false, false, true, "]"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewNextStack>,
    ),
    spec(
        REVIEW_PREVIOUS_STACK_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_PREVIOUS_STACK_LABEL,
        Chord::fixed(false, false, true, "["),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewPreviousStack>,
    ),
    spec(
        REVIEW_TOGGLE_NODE_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_TOGGLE_NODE_LABEL,
        Chord::fixed(false, false, false, "o"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewToggleNode>,
    ),
    spec(
        REVIEW_CLOSE_PANE_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_CLOSE_PANE_LABEL,
        Chord::fixed(false, false, false, "escape"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewClosePane>,
    ),
    spec(
        REVIEW_ZOOM_IN_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_ZOOM_IN_LABEL,
        Chord::fixed(false, false, true, "="),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewZoomIn>,
    ),
    spec(
        REVIEW_ZOOM_OUT_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_ZOOM_OUT_LABEL,
        Chord::fixed(false, false, false, "-"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewZoomOut>,
    ),
    spec(
        REVIEW_FIT_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_FIT_LABEL,
        Chord::fixed(false, false, false, "0"),
        &REVIEW_FIT_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewFit>,
    ),
    spec(
        REVIEW_MARK_READ_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_MARK_READ_LABEL,
        Chord::fixed(false, false, false, "m"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewMarkRead>,
    ),
    spec(
        REVIEW_SHORTCUT_HELP_ID,
        copy::SHORTCUT_GROUP_REVIEW,
        copy::SHORTCUT_REVIEW_HELP_LABEL,
        Chord::fixed(false, false, true, "/"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ReviewShortcutHelp>,
    ),
    spec(
        DIFF_PREVIOUS_HUNK_ID,
        copy::SHORTCUT_GROUP_DIFF,
        copy::SHORTCUT_DIFF_PREVIOUS_HUNK_LABEL,
        Chord::fixed(false, true, false, "["),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<DiffPreviousHunk>,
    ),
    spec(
        DIFF_NEXT_HUNK_ID,
        copy::SHORTCUT_GROUP_DIFF,
        copy::SHORTCUT_DIFF_NEXT_HUNK_LABEL,
        Chord::fixed(false, true, false, "]"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<DiffNextHunk>,
    ),
    spec(
        TOGGLE_BLAME_ID,
        copy::SHORTCUT_GROUP_DIFF,
        copy::SHORTCUT_TOGGLE_BLAME_LABEL,
        Chord::fixed(false, false, false, "b"),
        &NO_ALIASES,
        Some(OUTSIDE_TEXT_FIELD),
        action_of::<ToggleBlame>,
    ),
    spec(
        ISSUE_START_WORK_ID,
        copy::SHORTCUT_GROUP_ISSUES,
        copy::SHORTCUT_ISSUE_START_WORK_LABEL,
        Chord::fixed(false, false, false, "s"),
        &ISSUE_START_WORK_ALIASES,
        Some(ISSUES_LIST_SCOPE),
        action_of::<IssueStartWork>,
    ),
    spec(
        ISSUE_OPEN_IN_PROVIDER_ID,
        copy::SHORTCUT_GROUP_ISSUES,
        copy::SHORTCUT_ISSUE_OPEN_LABEL,
        Chord::fixed(false, false, false, "o"),
        &ISSUE_OPEN_ALIASES,
        Some(ISSUES_LIST_SCOPE),
        action_of::<IssueOpenInProvider>,
    ),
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
    pub changed: bool,
    pub context: Option<&'static str>,
    aliases: &'static [Chord],
    action: fn() -> Box<dyn Action>,
}

impl ShortcutEntry {
    fn from_spec(spec: &ShortcutSpec, chord: Option<Chord>, changed: bool) -> Self {
        Self {
            id: spec.id,
            group: spec.group,
            label: spec.label,
            chord,
            changed,
            context: spec.context,
            aliases: spec.aliases,
            action: spec.action,
        }
    }

    pub fn tokens(&self, platform: Platform) -> Vec<SharedString> {
        self.chord.iter().flat_map(|chord| chord.tokens(platform)).collect()
    }

    pub fn action(&self) -> Box<dyn Action> {
        (self.action)()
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

impl gpui::Global for ShortcutRegistry {}

impl ShortcutRegistry {
    pub fn chord_label(&self, id: &str) -> Option<SharedString> {
        let entry = self.entries.iter().find(|entry| entry.id == id)?;
        entry.chord.as_ref().map(|chord| chord.label(self.platform))
    }

    pub fn defaults(platform: Platform) -> Self {
        let entries = SPECS
            .iter()
            .map(|spec| ShortcutEntry::from_spec(spec, Some(spec.default.clone()), false))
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
                ShortcutEntry::from_spec(spec, chord, own.is_some())
            })
            .collect();
        Ok(Self { platform, entries })
    }

    pub fn rebind(&self, id: &'static str, rebinding: Rebinding) -> Result<BindingEdit> {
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
            self.entries.iter().any(|entry| {
                entry.id != id
                    && (entry.chord.as_ref() == Some(chord)
                        || (!entry.changed && entry.aliases.contains(chord)))
            })
        });
        if taken {
            return Err(Error::SettingsEdit {
                key: id,
                reason: SettingsEditRejection::ChordConflict,
            });
        }
        let chord = match rebinding {
            Rebinding::Record(chord) => Some(chord.setting_text()?),
            Rebinding::Reset => None,
            Rebinding::Clear => Some(KEYBOARD_UNBOUND.to_owned()),
        };
        Ok(BindingEdit { id, chord })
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

    pub fn commands(&self, query: &str) -> Vec<&ShortcutEntry> {
        let term = query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|entry| entry.id != OPEN_COMMAND_PALETTE_ID && entry.matches(&term))
            .collect()
    }

    fn bound_chords(&self) -> impl Iterator<Item = (&ShortcutEntry, &Chord)> {
        self.entries.iter().flat_map(|entry| {
            let aliases = entry.chord.iter().filter(|_| !entry.changed).flat_map(|_| entry.aliases);
            entry.chord.iter().chain(aliases).map(move |chord| (entry, chord))
        })
    }

    pub fn keystrokes(&self) -> Vec<(&'static str, String)> {
        self.bound_chords()
            .map(|(entry, chord)| (entry.id, chord.keystroke(self.platform)))
            .collect()
    }

    pub fn bindings(&self, cx: &App) -> Result<Vec<KeyBinding>> {
        let mut bindings = self
            .bound_chords()
            .map(|(entry, chord)| {
                let keystroke = chord.keystroke(self.platform);
                let context = entry.context.map(parse_context).transpose()?;
                KeyBinding::load(&keystroke, (entry.action)(), context, false, None, cx)
                    .map_err(|error| Error::Validation { reason: error.to_string() })
            })
            .collect::<Result<Vec<_>>>()?;
        for (keystroke, action) in [
            (FOCUS_NEXT_KEYSTROKE, Box::new(FocusNext) as Box<dyn Action>),
            (FOCUS_PREV_KEYSTROKE, Box::new(FocusPrev) as Box<dyn Action>),
        ] {
            let context = parse_context(FOCUS_TRAVERSAL_SCOPE)?;
            bindings.push(
                KeyBinding::load(keystroke, action, Some(context), false, None, cx)
                    .map_err(|error| Error::Validation { reason: error.to_string() })?,
            );
        }
        Ok(bindings)
    }

    pub fn bind(&self, cx: &mut App) -> Result<()> {
        cx.bind_keys(self.bindings(cx)?);
        Ok(())
    }
}
