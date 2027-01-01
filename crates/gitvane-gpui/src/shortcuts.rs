use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, SharedString, actions};
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::durable::{
    KEYBOARD_UNBOUND, KeyboardChord, KeyboardSettings, shortcuts_exclusive,
};
use workspace_runtime::settings_document::BindingEdit;

use crate::copy;

actions!(
    gitvane,
    [
        OpenShortcuts,
        OpenCommandPalette,
        RefreshRepositories,
        FocusSearch,
        FetchRepository,
        PullRepository,
        PushRepository,
        CommitStaged,
        UndoRepository,
        RedoRepository,
        ConfirmDialog,
        CancelDialog,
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
        ReviewNextCommit,
        ReviewPreviousCommit,
        ReviewAllChanges,
        ReviewNextCheckError,
        ReviewPreviousCheckError,
        ReviewToggleCheckWrap,
        ReviewNextThread,
        ReviewPreviousThread,
        ReviewPreviousFile,
        ReviewShowFiles,
        ReviewShowConstellation,
        ReviewShowFit,
        ReviewShortcutHelp,
        ReviewNextStack,
        ReviewPreviousStack,
        ReviewToggleNode,
        ReviewFit,
        ReviewNextPullRequest,
        ReviewPreviousPullRequest,
        ReviewToggleTree,
        ReviewMarkRead,
        ReviewApprove,
        ReviewRequestChanges,
        ReviewComment,
        ReviewSubmit,
        ReviewMerge,
        ReviewAutoMerge,
        DiffPreviousHunk,
        DiffNextHunk,
        ToggleBlame,
        PullRequestApprove,
        IssueStartWork,
        IssueGiveToAgent,
        IssueOpenInProvider,
        ToggleTerminal,
        ToggleTerminalPanel
    ]
);

pub use shared_types::shortcut_ids::*;

pub const APP_SHELL_CONTEXT: &str = "AppShell";
pub const TEXT_FIELD_CONTEXT: &str = "TextField";
pub const DIALOG_CONTEXT: &str = "ConfirmPanel";
const OUTSIDE_DIALOG: &str = "!ConfirmPanel";
const DIALOG_SCOPE: &str = "ConfirmPanel || (ConfirmPanel > Input)";
pub const TAB_OWNER_CONTEXT: &str = "TabOwner";
pub const TEXT_FIELD_TAB_OWNER_CONTEXT: &str = "TextField TabOwner";
pub const REPOSITORY_CONTEXT: &str = "RepositoryView";
pub const PULL_REQUESTS_LIST_CONTEXT: &str = "PullRequestsList";
const PULL_REQUESTS_LIST_SCOPE: &str = "PullRequestsList && !TextField";
pub const ISSUES_LIST_CONTEXT: &str = "IssuesList";
const ISSUES_LIST_SCOPE: &str = "IssuesList && !TextField";
const OUTSIDE_TEXT_FIELD: &str = "!TextField";
const OUTSIDE_CODE_EDITOR: &str = "!CodeEditor";
const OUTSIDE_TERMINAL: &str = "!Terminal";
const GIT_UNDO_SCOPE: &str = "!TextField && !CodeEditor && !Input && !Modal";
pub const MODAL_CONTEXT: &str = "Modal";
pub const CODE_EDITOR_CONTEXT: &str = "CodeEditor";
const FOCUS_TRAVERSAL_SCOPE: &str = "AppShell && !TabOwner";
const TEXT_FIELD_SAFE_KEYS: [&str; 2] = ["f8", "shift-f8"];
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
const OTHER_TOKEN_SEPARATOR: &str = "+";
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
        let separator = match platform {
            Platform::Mac => "",
            Platform::Other => OTHER_TOKEN_SEPARATOR,
        };
        self.tokens(platform)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(separator)
            .into()
    }
}

type ActionFactory = fn() -> Box<dyn Action>;

#[derive(Debug)]
pub struct ShortcutSpec {
    pub id: &'static str,
    pub group: ::texts::Text,
    pub label: ::texts::Text,
    default: Chord,
    aliases: &'static [Chord],
    pub context: Option<&'static str>,
    action: ActionFactory,
}

fn action_of<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

macro_rules! group_spec {
    ($name:ident, $group:expr) => {
        fn $name<A: Action + Default>(
            id: &'static str,
            label: ::texts::Text,
            default: Chord,
        ) -> ShortcutSpec {
            ShortcutSpec {
                id,
                group: $group,
                label,
                default,
                aliases: &[],
                context: None,
                action: action_of::<A>,
            }
        }
    };
}

group_spec!(nav, copy::SHORTCUT_GROUP_NAVIGATION);
group_spec!(workspace, copy::SHORTCUT_GROUP_WORKSPACE);
group_spec!(repo, copy::SHORTCUT_GROUP_REPO_ACTIONS);
group_spec!(review, copy::COMMON_REVIEW);
group_spec!(diff, copy::COMMON_DIFF);
group_spec!(issues, copy::COMMON_ISSUES);

impl ShortcutSpec {
    fn aliased(mut self, aliases: &'static [Chord]) -> Self {
        self.aliases = aliases;
        self
    }

    fn scoped(mut self, context: &'static str) -> Self {
        self.context = Some(context);
        self
    }

    fn outside_text(self) -> Self {
        self.scoped(OUTSIDE_TEXT_FIELD)
    }
}

const fn plain(key: &'static str) -> Chord {
    Chord::fixed(false, false, false, key)
}

const fn primary(key: &'static str) -> Chord {
    Chord::fixed(true, false, false, key)
}

const fn primary_shift(key: &'static str) -> Chord {
    Chord::fixed(true, false, true, key)
}

const fn shift(key: &'static str) -> Chord {
    Chord::fixed(false, false, true, key)
}

const fn primary_alt(key: &'static str) -> Chord {
    Chord::fixed(true, true, false, key)
}

const fn alt(key: &'static str) -> Chord {
    Chord::fixed(false, true, false, key)
}

static ZOOM_IN_ALIASES: [Chord; 4] =
    [primary("+"), primary_shift("="), primary_shift("+"), primary("add")];
static PALETTE_ALIASES: [Chord; 2] = [primary("k"), primary("p")];
static ZOOM_OUT_ALIASES: [Chord; 1] = [primary("subtract")];
static STAGE_ALIASES: [Chord; 1] = [plain("=")];
static ISSUE_START_WORK_ALIASES: [Chord; 1] = [Chord::fixed(false, false, true, "s")];
static ISSUE_OPEN_ALIASES: [Chord; 1] = [Chord::fixed(false, false, true, "o")];
static REVIEW_NEXT_FILE_ALIASES: [Chord; 2] = [plain("j"), plain("n")];
static REVIEW_PREVIOUS_FILE_ALIASES: [Chord; 1] = [plain("k")];
static REVIEW_FIT_ALIASES: [Chord; 1] = [plain("f")];

pub struct ReviewFixedKey {
    pub id: &'static str,
    keys: &'static [&'static str],
    pub label: ::texts::Text,
    action: ActionFactory,
}

impl ReviewFixedKey {
    pub fn tokens(&self) -> Vec<SharedString> {
        self.keys.iter().map(|key| display_key(key)).collect()
    }
}

const fn fixed_key<A: Action + Default>(
    id: &'static str,
    keys: &'static [&'static str],
    label: ::texts::Text,
) -> ReviewFixedKey {
    ReviewFixedKey { id, keys, label, action: action_of::<A> }
}

pub struct ListKeyHint {
    pub id: &'static str,
    keys: &'static [&'static str],
    pub label: ::texts::Text,
}

impl ListKeyHint {
    pub fn tokens(&self) -> Vec<SharedString> {
        self.keys.iter().map(|key| display_key(key)).collect()
    }
}

static LIST_KEY_HINTS: [ListKeyHint; 13] = [
    ListKeyHint { id: "next", keys: &["j", "down"], label: copy::SHORTCUT_LIST_NEXT_LABEL },
    ListKeyHint { id: "previous", keys: &["k", "up"], label: copy::SHORTCUT_LIST_PREVIOUS_LABEL },
    ListKeyHint { id: "first", keys: &["g", "g"], label: copy::SHORTCUT_LIST_FIRST_LABEL },
    ListKeyHint { id: "last", keys: &["shift-g", "end"], label: copy::SHORTCUT_LIST_LAST_LABEL },
    ListKeyHint { id: "search", keys: &["/"], label: copy::SHORTCUT_LIST_SEARCH_LABEL },
    ListKeyHint { id: "open", keys: &["enter"], label: copy::SHORTCUT_LIST_OPEN_LABEL },
    ListKeyHint {
        id: "extend",
        keys: &["shift-up", "shift-down"],
        label: copy::SHORTCUT_LIST_EXTEND_LABEL,
    },
    ListKeyHint {
        id: "extend-far",
        keys: &["shift-pageup", "shift-pagedown", "shift-home", "shift-end"],
        label: copy::SHORTCUT_LIST_EXTEND_FAR_LABEL,
    },
    ListKeyHint { id: "toggle", keys: &["shift-space"], label: copy::SHORTCUT_LIST_TOGGLE_LABEL },
    ListKeyHint { id: "collapse", keys: &["escape"], label: copy::SHORTCUT_LIST_COLLAPSE_LABEL },
    ListKeyHint { id: "menu", keys: &["shift-f10"], label: copy::SHORTCUT_LIST_MENU_LABEL },
    ListKeyHint { id: "all", keys: &["ctrl-a", "cmd-a"], label: copy::SHORTCUT_LIST_ALL_LABEL },
    ListKeyHint { id: "copy", keys: &["ctrl-c", "cmd-c"], label: copy::SHORTCUT_LIST_COPY_LABEL },
];

pub const REVIEW_NEXT_THREAD_KEY: ReviewFixedKey =
    fixed_key::<ReviewNextThread>("next-thread", &["u"], copy::SHORTCUT_REVIEW_NEXT_THREAD_LABEL);
pub const REVIEW_PREVIOUS_THREAD_KEY: ReviewFixedKey = fixed_key::<ReviewPreviousThread>(
    "previous-thread",
    &["shift-u"],
    copy::SHORTCUT_REVIEW_PREVIOUS_THREAD_LABEL,
);

static REVIEW_FIXED_KEYS: [ReviewFixedKey; 5] = [
    fixed_key::<ReviewNextCheckError>(
        "next-check-error",
        &["e", "f8"],
        copy::SHORTCUT_REVIEW_NEXT_CHECK_ERROR_LABEL,
    ),
    fixed_key::<ReviewPreviousCheckError>(
        "previous-check-error",
        &["shift-e", "shift-f8"],
        copy::SHORTCUT_REVIEW_PREVIOUS_CHECK_ERROR_LABEL,
    ),
    fixed_key::<ReviewToggleCheckWrap>(
        "toggle-check-wrap",
        &["w"],
        copy::SHORTCUT_REVIEW_TOGGLE_CHECK_WRAP_LABEL,
    ),
    REVIEW_NEXT_THREAD_KEY,
    REVIEW_PREVIOUS_THREAD_KEY,
];

static SPECS: LazyLock<Vec<ShortcutSpec>> = LazyLock::new(|| {
    vec![
        nav::<OpenCommandPalette>(
            OPEN_COMMAND_PALETTE_ID,
            copy::SHORTCUT_PALETTE_LABEL,
            primary_shift("p"),
        )
        .aliased(&PALETTE_ALIASES),
        nav::<NewTab>(NEW_TAB_ID, copy::TAB_NEW, primary("t")),
        nav::<CloseTab>(CLOSE_TAB_ID, copy::SHORTCUT_CLOSE_TAB_LABEL, primary("w")),
        nav::<MoveTabLeft>(MOVE_TAB_LEFT_ID, copy::SHORTCUT_MOVE_TAB_LEFT_LABEL, alt("left"))
            .outside_text(),
        nav::<MoveTabRight>(MOVE_TAB_RIGHT_ID, copy::SHORTCUT_MOVE_TAB_RIGHT_LABEL, alt("right"))
            .outside_text(),
        nav::<ShowRepository>(SHOW_REPOSITORY_ID, copy::PALETTE_ACTION_REPOSITORY, alt("2")),
        nav::<ShowPullRequests>(
            SHOW_PULL_REQUESTS_ID,
            copy::PALETTE_ACTION_PULL_REQUESTS,
            alt("3"),
        ),
        nav::<ShowAgents>(SHOW_AGENTS_ID, copy::SHORTCUT_SHOW_AGENTS_LABEL, alt("4")),
        workspace::<OpenSettings>(OPEN_SETTINGS_ID, copy::PALETTE_ACTION_SETTINGS, primary(",")),
        workspace::<OpenShortcuts>(OPEN_SHORTCUTS_ID, copy::SHORTCUT_OPEN_LABEL, primary("/")),
        workspace::<ZoomIn>(ZOOM_IN_ID, copy::SHORTCUT_ZOOM_IN_LABEL, primary("="))
            .aliased(&ZOOM_IN_ALIASES),
        workspace::<ZoomOut>(ZOOM_OUT_ID, copy::SHORTCUT_ZOOM_OUT_LABEL, primary("-"))
            .aliased(&ZOOM_OUT_ALIASES),
        workspace::<ZoomReset>(ZOOM_RESET_ID, copy::SHORTCUT_ZOOM_RESET_LABEL, primary("0")),
        repo::<StageSelected>(STAGE_SELECTED_ID, copy::SHORTCUT_STAGE_LABEL, plain("+"))
            .aliased(&STAGE_ALIASES)
            .outside_text(),
        repo::<UnstageSelected>(UNSTAGE_SELECTED_ID, copy::SHORTCUT_UNSTAGE_LABEL, plain("-"))
            .outside_text(),
        repo::<MoveCommitUp>(MOVE_COMMIT_UP_ID, copy::SHORTCUT_MOVE_COMMIT_UP_LABEL, alt("up"))
            .outside_text(),
        repo::<MoveCommitDown>(
            MOVE_COMMIT_DOWN_ID,
            copy::SHORTCUT_MOVE_COMMIT_DOWN_LABEL,
            alt("down"),
        )
        .outside_text(),
        repo::<UndoRepository>(UNDO_REPOSITORY_ID, copy::COMMON_UNDO, primary("z"))
            .scoped(GIT_UNDO_SCOPE),
        repo::<RedoRepository>(REDO_REPOSITORY_ID, copy::COMMON_REDO, primary_shift("z"))
            .scoped(GIT_UNDO_SCOPE),
        repo::<CommitStaged>(COMMIT_STAGED_ID, copy::SHORTCUT_COMMIT_LABEL, primary("enter"))
            .scoped(OUTSIDE_DIALOG),
        workspace::<ConfirmDialog>(
            CONFIRM_DIALOG_ID,
            copy::SHORTCUT_CONFIRM_DIALOG_LABEL,
            primary("enter"),
        )
        .scoped(DIALOG_SCOPE),
        workspace::<CancelDialog>(
            CANCEL_DIALOG_ID,
            copy::SHORTCUT_CANCEL_DIALOG_LABEL,
            plain("escape"),
        )
        .scoped(DIALOG_CONTEXT),
        repo::<FetchRepository>(
            FETCH_REPOSITORY_ID,
            copy::SHORTCUT_FETCH_LABEL,
            primary_shift("f"),
        ),
        repo::<PullRepository>(PULL_REPOSITORY_ID, copy::SHORTCUT_PULL_LABEL, primary_shift("l")),
        repo::<PushRepository>(PUSH_REPOSITORY_ID, copy::SHORTCUT_PUSH_LABEL, primary_alt("p")),
        nav::<FocusSearch>(FOCUS_SEARCH_ID, copy::SHORTCUT_FOCUS_SEARCH_LABEL, primary("f"))
            .scoped(OUTSIDE_CODE_EDITOR),
        repo::<RefreshRepositories>(
            REFRESH_REPOSITORY_ID,
            copy::SHORTCUT_REFRESH_LABEL,
            primary("r"),
        ),
        review::<ReviewNextFile>(
            REVIEW_NEXT_FILE_ID,
            copy::SHORTCUT_REVIEW_NEXT_FILE_LABEL,
            plain("]"),
        )
        .aliased(&REVIEW_NEXT_FILE_ALIASES)
        .outside_text(),
        review::<ReviewPreviousFile>(
            REVIEW_PREVIOUS_FILE_ID,
            copy::SHORTCUT_REVIEW_PREVIOUS_FILE_LABEL,
            plain("["),
        )
        .aliased(&REVIEW_PREVIOUS_FILE_ALIASES)
        .outside_text(),
        review::<ReviewNextCommit>(
            REVIEW_NEXT_COMMIT_ID,
            copy::SHORTCUT_REVIEW_NEXT_COMMIT_LABEL,
            plain("."),
        )
        .outside_text(),
        review::<ReviewPreviousCommit>(
            REVIEW_PREVIOUS_COMMIT_ID,
            copy::SHORTCUT_REVIEW_PREVIOUS_COMMIT_LABEL,
            plain(","),
        )
        .outside_text(),
        review::<ReviewAllChanges>(
            REVIEW_ALL_CHANGES_ID,
            copy::SHORTCUT_REVIEW_ALL_CHANGES_LABEL,
            shift("c"),
        )
        .outside_text(),
        review::<ReviewShowFiles>(
            REVIEW_SHOW_FILES_ID,
            copy::SHORTCUT_REVIEW_SHOW_FILES_LABEL,
            plain("1"),
        )
        .outside_text(),
        review::<ReviewShowConstellation>(
            REVIEW_SHOW_CONSTELLATION_ID,
            copy::SHORTCUT_REVIEW_SHOW_CONSTELLATION_LABEL,
            plain("3"),
        )
        .outside_text(),
        review::<ReviewShowFit>(
            REVIEW_SHOW_FIT_ID,
            copy::SHORTCUT_REVIEW_SHOW_FIT_LABEL,
            plain("4"),
        )
        .outside_text(),
        review::<ReviewShortcutHelp>(
            REVIEW_SHORTCUT_SHEET_ID,
            copy::SHORTCUT_REVIEW_HELP_LABEL,
            plain("?"),
        )
        .outside_text(),
        review::<ReviewNextStack>(
            REVIEW_NEXT_STACK_ID,
            copy::SHORTCUT_REVIEW_NEXT_STACK_LABEL,
            plain("}"),
        )
        .outside_text(),
        review::<ReviewPreviousStack>(
            REVIEW_PREVIOUS_STACK_ID,
            copy::SHORTCUT_REVIEW_PREVIOUS_STACK_LABEL,
            plain("{"),
        )
        .outside_text(),
        review::<ReviewToggleNode>(
            REVIEW_TOGGLE_NODE_ID,
            copy::SHORTCUT_REVIEW_TOGGLE_NODE_LABEL,
            plain("t"),
        )
        .outside_text(),
        review::<ReviewFit>(REVIEW_FIT_ID, copy::SHORTCUT_REVIEW_FIT_LABEL, plain("0"))
            .aliased(&REVIEW_FIT_ALIASES)
            .outside_text(),
        review::<ReviewNextPullRequest>(
            REVIEW_NEXT_PULL_REQUEST_ID,
            copy::SHORTCUT_REVIEW_NEXT_PULL_REQUEST_LABEL,
            shift("n"),
        )
        .outside_text(),
        review::<ReviewPreviousPullRequest>(
            REVIEW_PREVIOUS_PULL_REQUEST_ID,
            copy::SHORTCUT_REVIEW_PREVIOUS_PULL_REQUEST_LABEL,
            shift("p"),
        )
        .outside_text(),
        review::<ReviewToggleTree>(
            REVIEW_TOGGLE_TREE_ID,
            copy::SHORTCUT_REVIEW_TOGGLE_TREE_LABEL,
            plain("i"),
        )
        .outside_text(),
        review::<ReviewMarkRead>(
            REVIEW_TOGGLE_REVIEWED_ID,
            copy::SHORTCUT_REVIEW_MARK_READ_LABEL,
            plain("m"),
        )
        .outside_text(),
        review::<ReviewApprove>(
            REVIEW_APPROVE_ID,
            copy::COMMON_APPROVE_THE_PULL_REQUEST,
            plain("a"),
        )
        .outside_text(),
        review::<ReviewRequestChanges>(
            REVIEW_REQUEST_CHANGES_ID,
            copy::SHORTCUT_REVIEW_REQUEST_CHANGES_LABEL,
            plain("r"),
        )
        .outside_text(),
        review::<ReviewComment>(REVIEW_COMMENT_ID, copy::SHORTCUT_REVIEW_COMMENT_LABEL, plain("c"))
            .outside_text(),
        review::<ReviewSubmit>(REVIEW_SUBMIT_ID, copy::SHORTCUT_REVIEW_SUBMIT_LABEL, plain("v"))
            .outside_text(),
        review::<ReviewMerge>(REVIEW_MERGE_ID, copy::SHORTCUT_REVIEW_MERGE_LABEL, shift("m"))
            .outside_text(),
        review::<ReviewAutoMerge>(
            REVIEW_AUTO_MERGE_ID,
            copy::SHORTCUT_REVIEW_AUTO_MERGE_LABEL,
            shift("a"),
        )
        .outside_text(),
        diff::<DiffPreviousHunk>(
            DIFF_PREVIOUS_HUNK_ID,
            copy::SHORTCUT_DIFF_PREVIOUS_HUNK_LABEL,
            alt("["),
        )
        .outside_text(),
        diff::<DiffNextHunk>(DIFF_NEXT_HUNK_ID, copy::SHORTCUT_DIFF_NEXT_HUNK_LABEL, alt("]"))
            .outside_text(),
        diff::<ToggleBlame>(TOGGLE_BLAME_ID, copy::SHORTCUT_TOGGLE_BLAME_LABEL, plain("b"))
            .outside_text(),
        review::<PullRequestApprove>(
            PULL_REQUEST_APPROVE_ID,
            copy::SHORTCUT_PULL_REQUEST_APPROVE_LABEL,
            plain("a"),
        )
        .scoped(PULL_REQUESTS_LIST_SCOPE),
        issues::<IssueStartWork>(
            ISSUE_START_WORK_ID,
            copy::SHORTCUT_ISSUE_START_WORK_LABEL,
            plain("s"),
        )
        .aliased(&ISSUE_START_WORK_ALIASES)
        .scoped(ISSUES_LIST_SCOPE),
        issues::<IssueGiveToAgent>(
            ISSUE_GIVE_TO_AGENT_ID,
            copy::SHORTCUT_ISSUE_GIVE_TO_AGENT_LABEL,
            plain("g"),
        )
        .scoped(ISSUES_LIST_SCOPE),
        issues::<IssueOpenInProvider>(
            ISSUE_OPEN_IN_PROVIDER_ID,
            copy::SHORTCUT_ISSUE_OPEN_LABEL,
            plain("o"),
        )
        .aliased(&ISSUE_OPEN_ALIASES)
        .scoped(ISSUES_LIST_SCOPE),
        workspace::<ToggleTerminal>(
            TOGGLE_TERMINAL_ID,
            copy::SHORTCUT_TOGGLE_TERMINAL_LABEL,
            primary_shift("j"),
        ),
        workspace::<ToggleTerminalPanel>(
            TOGGLE_TERMINAL_PANEL_ID,
            copy::SHORTCUT_TOGGLE_TERMINAL_PANEL_LABEL,
            primary_alt("j"),
        ),
    ]
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rebinding {
    Record(Chord),
    Reset,
    Clear,
}

#[derive(Debug, Clone)]
pub struct ShortcutEntry {
    spec: &'static ShortcutSpec,
    pub chord: Option<Chord>,
    pub changed: bool,
}

impl std::ops::Deref for ShortcutEntry {
    type Target = ShortcutSpec;

    fn deref(&self) -> &ShortcutSpec {
        self.spec
    }
}

impl ShortcutEntry {
    pub fn tokens(&self, platform: Platform) -> Vec<SharedString> {
        self.chord.iter().flat_map(|chord| chord.tokens(platform)).collect()
    }

    pub fn action(&self) -> Box<dyn Action> {
        (self.action)()
    }
}

#[derive(Debug, Clone)]
pub struct ShortcutRegistry {
    platform: Platform,
    entries: Vec<ShortcutEntry>,
}

impl gpui::Global for ShortcutRegistry {}

struct ComponentBindings(Vec<KeyBinding>);

impl gpui::Global for ComponentBindings {}

pub fn capture_component_bindings(cx: &mut App) {
    let bindings = cx.key_bindings().borrow().bindings().cloned().collect();
    cx.set_global(ComponentBindings(bindings));
}

pub fn rebind_keys(bindings: Vec<KeyBinding>, cx: &mut App) -> Result<()> {
    if !cx.has_global::<ComponentBindings>() {
        return Err(Error::Validation {
            reason: copy::SHORTCUTS_COMPONENT_BINDINGS_MISSING.to_owned(),
        });
    }
    let components = cx.global::<ComponentBindings>().0.clone();
    cx.clear_key_bindings();
    cx.bind_keys(components);
    cx.bind_keys(bindings);
    Ok(())
}

impl ShortcutRegistry {
    pub fn chord_label(&self, id: &str) -> Option<SharedString> {
        let entry = self.entries.iter().find(|entry| entry.id == id)?;
        entry.chord.as_ref().map(|chord| chord.label(self.platform))
    }

    pub fn hint(&self, label: &str, id: &str) -> SharedString {
        match self.chord_label(id) {
            Some(chord) => copy::with_shortcut(label, &chord).into(),
            None => SharedString::from(label.to_owned()),
        }
    }

    pub fn defaults(platform: Platform) -> Self {
        let entries = SPECS
            .iter()
            .map(|spec| ShortcutEntry { spec, chord: Some(spec.default.clone()), changed: false })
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
                let collides = saved.iter().any(|(saved_id, chord)| {
                    chord.as_ref() == Some(&spec.default) && !shortcuts_exclusive(spec.id, saved_id)
                });
                let chord = match own {
                    Some(chord) => chord.clone(),
                    None if collides => None,
                    None => Some(spec.default.clone()),
                };
                ShortcutEntry { spec, chord, changed: own.is_some() }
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
        let recorded = matches!(rebinding, Rebinding::Record(_));
        let taken = chord.as_ref().is_some_and(|chord| {
            let keystroke = chord.keystroke(self.platform);
            (recorded
                && REVIEW_FIXED_KEYS.iter().any(|fixed| fixed.keys.contains(&keystroke.as_str())))
                || self.entries.iter().any(|entry| {
                    entry.id != id
                        && !shortcuts_exclusive(spec.id, entry.id)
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

    pub fn sections(&self, query: &str) -> Vec<(::texts::Text, Vec<&ShortcutEntry>)> {
        let term = query.trim().to_lowercase();
        copy::SHORTCUT_GROUP_ORDER
            .iter()
            .map(|group| {
                let rows = self
                    .entries
                    .iter()
                    .filter(|entry| {
                        entry.group == *group
                            && (term.is_empty()
                                || entry.label.to_lowercase().contains(&term)
                                || entry.group.to_lowercase().contains(&term))
                    })
                    .collect::<Vec<_>>();
                (*group, rows)
            })
            .filter(|(_, rows)| !rows.is_empty())
            .collect()
    }

    pub fn list_key_hints(&self, query: &str) -> Vec<&'static ListKeyHint> {
        let term = query.trim().to_lowercase();
        LIST_KEY_HINTS
            .iter()
            .filter(|hint| term.is_empty() || hint.label.to_lowercase().contains(&term))
            .collect()
    }

    pub fn review_fixed_keys(&self, query: &str) -> Vec<&'static ReviewFixedKey> {
        let term = query.trim().to_lowercase();
        REVIEW_FIXED_KEYS
            .iter()
            .filter(|fixed| term.is_empty() || fixed.label.to_lowercase().contains(&term))
            .collect()
    }

    pub fn commands(&self) -> Vec<&ShortcutEntry> {
        self.entries.iter().filter(|entry| entry.id != OPEN_COMMAND_PALETTE_ID).collect()
    }

    fn bound_chords(&self) -> impl Iterator<Item = (&ShortcutEntry, &Chord)> {
        self.entries.iter().flat_map(|entry| {
            let aliases = entry.chord.iter().filter(|_| !entry.changed).flat_map(|_| entry.aliases);
            entry.chord.iter().chain(aliases).map(move |chord| (entry, chord))
        })
    }

    fn claimed_by_terminal(chord: &Chord) -> bool {
        chord.primary && !chord.alt && !chord.shift && matches!(chord.key.as_str(), "w" | "t" | "f")
    }

    fn terminal_exempt(&self, entry: &ShortcutEntry, chord: &Chord) -> bool {
        [TOGGLE_TERMINAL_ID, TOGGLE_TERMINAL_PANEL_ID].contains(&entry.id)
            || (entry.id == OPEN_COMMAND_PALETTE_ID && chord.shift)
            || (self.platform == Platform::Mac
                && chord.primary
                && entry.group != copy::SHORTCUT_GROUP_REPO_ACTIONS
                && !Self::claimed_by_terminal(chord))
    }

    fn suppressed_in_terminal(scope: &str) -> String {
        format!("{scope} && {OUTSIDE_TERMINAL}")
    }

    fn bound_context(
        &self,
        entry: &ShortcutEntry,
        chord: &Chord,
    ) -> Result<Option<Rc<KeyBindingContextPredicate>>> {
        if self.terminal_exempt(entry, chord) {
            return entry.context.map(parse_context).transpose();
        }
        let scope = match entry.context {
            Some(context) => Self::suppressed_in_terminal(context),
            None => OUTSIDE_TERMINAL.to_owned(),
        };
        parse_context(&scope).map(Some)
    }

    pub fn bindings(&self, cx: &App) -> Result<Vec<KeyBinding>> {
        let mut bindings = self
            .bound_chords()
            .map(|(entry, chord)| {
                let keystroke = chord.keystroke(self.platform);
                let context = self.bound_context(entry, chord)?;
                KeyBinding::load(&keystroke, (entry.action)(), context, false, None, cx)
                    .map_err(|error| Error::Validation { reason: error.to_string() })
            })
            .collect::<Result<Vec<_>>>()?;
        let fixed = REVIEW_FIXED_KEYS
            .iter()
            .flat_map(|fixed| fixed.keys.iter().map(|key| (*key, fixed.action)))
            .map(|(key, action)| {
                let scope = if TEXT_FIELD_SAFE_KEYS.contains(&key) {
                    APP_SHELL_CONTEXT
                } else {
                    OUTSIDE_TEXT_FIELD
                };
                (key, action, scope)
            });
        let focus = [
            (FOCUS_NEXT_KEYSTROKE, action_of::<FocusNext> as ActionFactory),
            (FOCUS_PREV_KEYSTROKE, action_of::<FocusPrev> as ActionFactory),
        ]
        .into_iter()
        .map(|(key, action)| (key, action, FOCUS_TRAVERSAL_SCOPE));
        for (keystroke, action, scope) in fixed.chain(focus) {
            let scope = Self::suppressed_in_terminal(scope);
            bindings.push(
                KeyBinding::load(
                    keystroke,
                    action(),
                    Some(parse_context(&scope)?),
                    false,
                    None,
                    cx,
                )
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
