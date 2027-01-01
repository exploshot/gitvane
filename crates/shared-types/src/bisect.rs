pub const MAX_BISECT_PATHS: usize = 64;
pub const MAX_BISECT_CANDIDATES: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BisectRequest {
    pub good: String,
    pub bad: String,
    #[serde(default)]
    pub first_parent: bool,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BisectPreview {
    pub good: String,
    pub bad: String,
    pub first_commit: String,
    pub commits: u32,
    pub steps: Option<u32>,
    pub merge_base_first: bool,
    pub worktree_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BisectOrigin {
    Own,
    Other,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BisectVerdict {
    Good,
    Bad,
    Skip,
    Next,
    TakeBack,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BisectTerms {
    pub bad: String,
    pub good: String,
}

impl Default for BisectTerms {
    fn default() -> Self {
        Self { bad: "bad".to_owned(), good: "good".to_owned() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BisectMark {
    pub commit_oid: String,
    pub verdict: BisectVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BisectPhase {
    Testing,
    NeedsGood,
    NeedsBad,
    OffCommit,
    Found { commit: String },
    Ambiguous,
    FixedSince { merge_base: String },
    Leftover,
    WithoutCheckout,
    Unreadable { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BisectState {
    pub worktree_path: String,
    pub origin: BisectOrigin,
    pub phase: BisectPhase,
    pub terms: BisectTerms,
    pub current: Option<String>,
    pub good: Vec<String>,
    pub bad: Vec<String>,
    pub skipped: Vec<String>,
    pub marks: Vec<BisectMark>,
    pub candidates: Vec<String>,
    pub more_candidates: bool,
    pub steps_left: Option<u32>,
    pub first_parent: bool,
    pub paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BisectRunStop {
    CommandNotRunnable { exit_code: i32 },
    ExitCode { exit_code: i32 },
    Signal { signal: i32 },
    TimedOut,
    StartFailed { reason: String },
}
