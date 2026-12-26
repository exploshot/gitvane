#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleListing {
    pub entries: Vec<SubmoduleEntry>,
    pub truncation: Option<SubmoduleTruncation>,
    pub issues: Vec<SubmoduleIssue>,
}

impl SubmoduleListing {
    pub fn repinned(&self, earlier: &Self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.presence == SubmodulePresence::Present
                    && matches!(entry.head_pin, SubmodulePin::Pinned { .. })
                    && !earlier.entries.iter().any(|before| {
                        before.path == entry.path && before.head_pin == entry.head_pin
                    })
            })
            .map(|entry| entry.path.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleEntry {
    pub path: String,
    pub metadata: SubmoduleMetadata,
    pub head_pin: SubmodulePin,
    pub index_pin: SubmoduleIndexPin,
    pub presence: SubmodulePresence,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmoduleMetadata {
    Configured { name: String, url: Option<SubmoduleUrl> },
    Undeclared,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmodulePin {
    Pinned { oid: String },
    Absent,
    NotGitlink,
    Unborn,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmoduleIndexPin {
    Staged { oid: String },
    Absent,
    NotGitlink,
    Conflicted { base: Option<String>, ours: Option<String>, theirs: Option<String> },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmodulePresence {
    Missing,
    Empty,
    NotARepository,
    Present,
    Refused { reason: SubmoduleRefusal },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleUrl {
    pub display: String,
    pub scheme: SubmoduleUrlScheme,
    pub redacted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleUrlScheme {
    Https,
    Http,
    Ssh,
    Git,
    ScpLike,
    File,
    Relative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleRefusal {
    PathEscapesWorktree,
    PathIsSymlink,
    PathIsNotDirectory,
    PathUnreadable,
    GitdirIsSymlink,
    GitdirEscapesRepository,
    GitdirUnreadable,
    WorkdirNotOwnedByChild,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleTruncation {
    EntryBudgetExhausted,
    MetadataBudgetExhausted,
    HeadTreeBudgetExhausted,
    IndexBudgetExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleIssue {
    pub path: Option<String>,
    pub reason: SubmoduleIssueReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleIssueReason {
    GitmodulesTooLarge,
    GitmodulesIsSymlink,
    GitmodulesUnreadable,
    GitmodulesMalformed,
    PathRejected,
    PathTooDeep,
    PathTooLong,
    DuplicatePath,
    NameRejected,
    UrlRejected,
    UrlUnsupportedForm,
    IndexUnreadable,
    HeadUnreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleInspection {
    pub entry: SubmoduleEntry,
    pub checkout: SubmoduleCheckout,
}

impl SubmoduleCheckout {
    pub fn left_behind(&self) -> Option<LeftBehind> {
        match self {
            Self::Available { dirty, matches_head_pin: Some(false), .. } => {
                Some(if *dirty == SubmoduleDirty::Clean {
                    LeftBehind::Updatable
                } else {
                    LeftBehind::HoldsChanges
                })
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftBehind {
    Updatable,
    HoldsChanges,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmoduleCheckout {
    Missing,
    NotARepository,
    Refused {
        reason: SubmoduleRefusal,
    },
    Unreadable {
        reason: SubmoduleOpenFailure,
    },
    Available {
        #[serde(rename = "workdirPath")]
        workdir_path: String,
        head: SubmoduleHead,
        dirty: SubmoduleDirty,
        #[serde(rename = "matchesHeadPin")]
        matches_head_pin: Option<bool>,
        #[serde(rename = "matchesIndexPin")]
        matches_index_pin: Option<bool>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleOpenFailure {
    NotAGitRepository,
    Bare,
    HeadUnreadable,
    IndexUnreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmoduleHead {
    Unborn,
    Detached { oid: String },
    Branch { name: String, oid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SubmoduleDirty {
    Clean,
    Dirty { modified: u32, staged: u32, untracked: u32, truncated: bool },
    Unknown { reason: SubmoduleDirtyUnknown },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleDirtyUnknown {
    IndexTooLarge,
    HeadTreeBudgetExhausted,
    WorktreeBudgetExhausted,
    TimeBudgetExhausted,
    ContentFiltersUnsupported,
    ContentBudgetExhausted,
    FileTooLarge,
    IgnoreBudgetExhausted,
    UnsupportedIgnoreRules,
    NestedChildOutOfScope,
    FilemodeUnsupported,
    PathNotUtf8,
    PathRefused,
    ScanFailed,
}
