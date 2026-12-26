use crate::agent_runtime::IsolationClass;
use crate::branch_integration::BranchIntegrationRequest;
use crate::local_checks::LocalCheckStatus;
use serde::{Deserialize, Serialize};
use shared_errors::ReleaseRejection;

pub const MAX_RELEASE_STEPS: usize = 20;
pub const MAX_RELEASE_LEAVING_COMMITS: usize = 2_000;
pub const MAX_RELEASE_PREVIEW_COMMITS: usize = 50;
pub const MAX_RELEASE_CONFLICT_PATHS: usize = 100;
pub const MAX_RELEASE_OUTPUT_BYTES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromotionMode {
    FastForwardOnly,
    MergeCommit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum FlowReleaseSettings {
    Fetch {
        remote: String,
    },
    Promote {
        remote: String,
        from: String,
        to: String,
        mode: PromotionMode,
    },
    Tag {
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Push {
        remote: String,
    },
    Command {
        branch: String,
        command: String,
        timeout_secs: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseStep {
    pub node_id: String,
    pub settings: FlowReleaseSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePlanRequest {
    pub steps: Vec<ReleaseStep>,
    pub first_node_id: String,
    pub tag_name: Option<String>,
    pub isolation: Option<IsolationClass>,
    pub recorded: ReleaseRecorded,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseRecorded {
    pub branches: Vec<ReleaseRecordedBranch>,
    pub tag: Option<ReleaseRecordedTag>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseRecordedBranch {
    pub branch: String,
    pub commit: Option<String>,
    pub publish: bool,
    pub pushed: bool,
    pub refused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseRecordedTag {
    pub commit: String,
    pub object: String,
    pub created: bool,
    pub pushed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReleaseObject {
    Known(String),
    ProducedBy(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseAddress {
    pub remote: String,
    pub shown_url: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PromotionChange {
    Nothing {},
    FastForward { commits: u32 },
    Merge { tree: String, commits: u32 },
    Conflict { paths: Vec<String>, omitted: u32, commits: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReleaseTagState {
    Create {},
    KeepLocal { object: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePushRef {
    pub ref_name: String,
    pub before: Option<String>,
    pub after: ReleaseObject,
    pub commits: u32,
    pub found: Option<String>,
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePushHook {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseSourceMove {
    pub before: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReleaseAction {
    Fetch {
        address: ReleaseAddress,
    },
    Promote {
        source_ref: String,
        source: ReleaseObject,
        target_ref: String,
        local_before: Option<String>,
        base: ReleaseObject,
        change: PromotionChange,
        source_move: Option<ReleaseSourceMove>,
    },
    Tag {
        name: String,
        target: ReleaseObject,
        message: Option<String>,
        state: ReleaseTagState,
    },
    Push {
        address: ReleaseAddress,
        refs: Vec<ReleasePushRef>,
        hook: Option<ReleasePushHook>,
    },
    Command {
        command: String,
        commit: ReleaseObject,
        isolation: IsolationClass,
        timeout_secs: u64,
    },
    Undecided {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePlanStep {
    pub node_id: String,
    pub action: ReleaseAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePlan {
    pub steps: Vec<ReleasePlanStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseCommit {
    pub oid: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseCommitList {
    pub node_id: String,
    pub ref_name: String,
    pub commits: Vec<ReleaseCommit>,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseBlock {
    pub node_id: String,
    pub reason: ReleaseRejection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePreview {
    pub plan: ReleasePlan,
    pub blocks: Vec<ReleaseBlock>,
    pub notices: Vec<ReleaseBlock>,
    pub commits: Vec<ReleaseCommitList>,
    pub suggested_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseApproval {
    pub plan: ReleasePlan,
    pub digest: String,
    pub approved_at_ms: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReleaseEffect {
    Fetched {
        remote: String,
        updated_refs: u32,
    },
    NothingToPromote {
        target_ref: String,
        tip: String,
    },
    Promoted {
        target_ref: String,
        before: Option<String>,
        after: String,
    },
    ConflictOpened {
        session: Box<BranchIntegrationRequest>,
        worktree_path: String,
        before: Option<String>,
        paths: Vec<String>,
    },
    Tagged {
        name: String,
        object: String,
        target: String,
        created: bool,
    },
    Pushed {
        remote: String,
        ref_name: String,
        before: Option<String>,
        after: String,
        found_done: bool,
    },
    PushRefused {
        remote: String,
        ref_name: String,
        detail: String,
    },
    PushUnknown {
        remote: String,
        ref_name: String,
        after: Option<String>,
    },
    CommandRan {
        commit: String,
        status: LocalCheckStatus,
        output: String,
    },
    PutBack {
        target_ref: String,
        from: String,
        to: Option<String>,
    },
    TagRemoved {
        name: String,
        object: String,
    },
    PushNotSent {
        remote: String,
        ref_name: String,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseResult {
    pub node_id: String,
    pub at_ms: i64,
    pub effect: ReleaseEffect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseRun {
    pub tag_name: Option<String>,
    pub approvals: Vec<ReleaseApproval>,
    pub results: Vec<ReleaseResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PromoteBranchChange {
    FastForward {
        to: String,
    },
    Merge {
        base: String,
        source: String,
        tree: Option<String>,
        source_move: Option<ReleaseSourceMove>,
    },
    PutBack {
        to: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromoteBranchRequest {
    pub target_ref: String,
    pub expected_oid: Option<String>,
    pub source_ref: String,
    pub change: PromoteBranchChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PromoteBranchOutcome {
    Moved {
        before: Option<String>,
        after: Option<String>,
    },
    Conflicted {
        session: Box<BranchIntegrationRequest>,
        worktree_path: String,
        before: Option<String>,
        paths: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseRefState {
    pub ref_name: String,
    pub local: Option<String>,
    pub remote: Option<String>,
    pub peeled: Option<String>,
    pub parents: Vec<String>,
    pub tree: Option<String>,
    pub tag_message: Option<String>,
}
