use crate::MergeCleanupRecoveryOutcome;
use crate::stack::StackMergePatchPairing;

// see NGG-434: editing a DTO here requires `pnpm generate:types` before
// `pnpm typecheck` reflects it; the generated bindings are gitignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BranchContentEquivalence {
    Reachable,
    PatchIdentity,
    TreeEquivalence,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchCommitSummary {
    pub commit_oid: String,
    pub subject: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchLandedEvidence {
    pub equivalence: BranchContentEquivalence,
    pub base_tip_oid: String,
    pub matched: Vec<StackMergePatchPairing>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchSupersededEvidence {
    pub base_tip_oid: String,
    pub fork_oid: String,
    pub matched: Vec<StackMergePatchPairing>,
    pub unmatched_branch_commits: Vec<String>,
    pub superseded_paths: Vec<String>,
    pub superseding_base_commits: Vec<BranchCommitSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchDivergedEvidence {
    pub fork_oid: Option<String>,
    pub branch_commits_since_fork: Vec<BranchCommitSummary>,
    pub branch_paths_since_fork: Vec<String>,
    pub unmerged_paths: Vec<String>,
    pub conflicting_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchScanLimitEvidence {
    pub walked_from_oid: String,
    pub max_commits: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum BranchTipUnresolvedCause {
    Symbolic,
    Other { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum BranchUnclassifiedReason {
    ScanLimitExceeded { evidence: BranchScanLimitEvidence },
    ClassificationRefused { message: String },
    TipUnresolved { cause: BranchTipUnresolvedCause },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum BranchContentVerdict {
    Landed { evidence: BranchLandedEvidence },
    Superseded { evidence: BranchSupersededEvidence },
    Diverged { evidence: BranchDivergedEvidence },
    Unclassified { reason: BranchUnclassifiedReason },
}

// see NGG-445
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchGoneUniqueContentEvidence {
    pub unreachable_commit_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum BranchHygieneVerdict {
    Fresh,
    Landed {
        evidence: BranchLandedEvidence,
    },
    Superseded {
        evidence: BranchSupersededEvidence,
    },
    Diverged {
        evidence: BranchDivergedEvidence,
    },
    Gone {
        #[serde(rename = "upstreamRef")]
        upstream_ref: String,
        content: BranchContentVerdict,
        #[serde(rename = "uniqueContent")]
        unique_content: Option<BranchGoneUniqueContentEvidence>,
    },
    Unclassified {
        reason: BranchUnclassifiedReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BranchWorktreeCleanliness {
    Clean,
    Dirty,
    Ignored,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchWorktreeBinding {
    pub path: String,
    pub cleanliness: BranchWorktreeCleanliness,
    pub unavailable_reason: Option<String>,
    pub locked: bool,
    pub prunable: bool,
    pub is_current: bool,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchHygieneEntry {
    pub branch_name: String,
    pub tip_oid: Option<String>,
    pub is_head: bool,
    pub upstream_ref: Option<String>,
    pub last_activity_unix_seconds: Option<i64>,
    pub verdict: BranchHygieneVerdict,
    pub worktree: Option<BranchWorktreeBinding>,
    pub worktrees: Vec<BranchWorktreeBinding>,
    pub worktree_path: Option<String>,
    pub worktree_paths: Vec<String>,
    pub worktree_dirty: Option<bool>,
    pub commits_since_fork: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchHygieneReport {
    pub base_ref: String,
    pub base_ref_name: String,
    pub base_tip_oid: String,
    pub entries: Vec<BranchHygieneEntry>,
    pub health: Option<BranchHealthReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchHealthReport {
    pub stale_after_days: u32,
    pub rows: Vec<BranchHealthRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchHealthRow {
    pub branch_name: String,
    pub tip_oid: Option<String>,
    pub age_days: Option<u64>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub stale: bool,
    pub merged: bool,
    pub debt: Option<u64>,
    pub reason: BranchHealthReason,
    pub protected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BranchHealthReason {
    Unknown,
    Merged,
    Stale,
    Diverged,
    Current,
}

// see NGG-398: the caller echoes back the verdict and tip it observed, so a
// stale classification (branch moved since the report was read) is refused
// rather than acted on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchRemovalRequest {
    pub branch_name: String,
    pub observed_tip_oid: String,
    pub observed_verdict: BranchHygieneVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchRemovalOutcome {
    pub branch_name: String,
    pub removed_worktree_path: Option<String>,
    pub backup_ref: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchRemovalUndo {
    pub branch_name: String,
    pub restored_tip_oid: String,
}
