use std::path::PathBuf;

use gitvane_core::ci_finished::{CHECK_FAILURE_STATES, CHECK_NEUTRAL_STATES, CHECK_SUCCESS_STATES};
use gitvane_core::remote_stacks::{REMOTE_BRANCH_REF_PREFIX, RemoteStack, RemoteStackGap};
use gitvane_core::stack_commands::{ReparentStackPlan, STACK_UPSTREAM_MERGE_SCAN_LIMIT};
use gitvane_core::stack_panel::{StackImportOffer, StackPanelData, StackUpstreamMergeCheck};
use gitvane_core::stack_plan::owned_branches;
use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ConflictAgentDraft, ConflictAgentLane, ConflictAgentProposal, ForeignStackTool, PrQueryState,
    PrReviewDecision, RepositoryUnavailableReason, Stack, StackAffectedRef, StackBranchPullRequest,
    StackBranchSummary, StackBranchUnavailable, StackEdge, StackId, StackImportOutcome,
    StackImportPreview, StackMembershipChoice, StackMembershipKeep, StackMergeDetection,
    StackMergeKind, StackMergePatchPairing, StackNode, StackNodeOutcome, StackNodePreview,
    StackNodePreviewVerdict, StackOperation, StackOperationKind, StackOperationState, StackPause,
    StackPauseReason, StackPreview, StackPreviewEdge, StackProjectedChain, StackProvenance,
    StackProviderBinding, StackResolutionTier, StackRestorePoint, StackRestorePointRefusal,
    StackRestorePointStatus, StackStepAction, StackStepState, StackSubmissionAction,
    StackSubmissionOutcome, StackSubmissionPreview, StackSubmissionReceipt,
    StackSubmissionRejection, StackSubmissionRemoteTip, StackSyntheticAnchorVerdict,
};
use std::collections::{BTreeMap, BTreeSet};
use workspace_runtime::graph_rows::{RailStyle, RowRail};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::stack_operation::{
    AgentLane, AgentTrack, agent_entries, pause_detail, pause_entries, selected_pause,
    step_entries, tier_label,
};
use crate::model::times::relative_long;
use crate::model::{
    InspectorField, LoadGate, ManagementConfirmation, PullRequestRowView, SidebarKey,
    cursor_target, short_oid, stack_rails,
};

const MILLIS_PER_SECOND: i64 = 1000;
const RESTORE_POINT_VISIBLE_LIMIT: usize = 3;
const CANDIDATE_VISIBLE_LIMIT: usize = 3;
const PIPELINE_RUNNING_STATES: [&str; 5] =
    ["running", "preparing", "waiting_for_resource", "expected", "pending"];
const PIPELINE_PENDING_STATES: [&str; 3] = ["created", "manual", "scheduled"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackAction {
    Refresh,
    Select(usize),
    Preview,
    PreviewSubtree,
    PreviewSubmission,
    SubmitSubtree,
    Submit,
    CheckUpstream,
    ContinueUpstreamScan,
    ReparentUpstream,
    SelectUpstreamStack,
    DismissUpstream,
    SetMode(StackMode),
    SelectBranch(usize),
    WalkPrevious,
    WalkNext,
    Apply,
    DiscardPreview,
    Continue(usize),
    Skip(usize),
    Abort(usize),
    SelectPause(usize),
    OpenResolver,
    ResolveWithAgent,
    AcceptAgentProposal,
    RejectAgentProposal,
    ResolveBranch(usize),
    Restore(usize),
    Recover(usize),
    Adopt(usize),
    CheckoutRemote(usize),
    AdoptRemote(usize),
    Import(usize),
    ToggleMembership(usize),
    CloseImportReview,
    OpenImport,
    OpenRename,
    OpenPlan,
    CloseForm,
    Rename,
    Checkout(usize),
    AdoptTip(usize),
    OpenDiff(usize),
    OpenPullRequest(usize),
    CopyName(usize),
    ToggleCommits(usize),
    ToggleRestore(usize),
    RefreshCheckout(usize),
    ToggleRestoreOverflow,
    ToggleMenu,
    ToggleCandidateOverflow,
    ToggleRecoveries,
    ToggleUpstreamReview,
    ToggleOperation(usize),
    ToggleLane(usize),
    History(usize),
    HistoryCommit(usize, usize),
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StackMode {
    #[default]
    Native,
    Tree,
    Overview,
}

impl StackMode {
    pub const ALL: [StackMode; 3] = [Self::Native, Self::Tree, Self::Overview];

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => copy::STACK_MODE_NATIVE,
            Self::Tree => copy::STACK_MODE_TREE,
            Self::Overview => copy::STACK_MODE_OVERVIEW,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackPlan {
    Preview(Stack, Option<String>),
    PreviewSubmission(StackId, Option<String>),
    Submit(Box<StackSubmissionPreview>),
    CheckUpstream(Vec<Stack>, Vec<StackBranchSummary>, std::ops::Range<usize>),
    Reparent(Box<ReparentStackPlan>),
    Apply(Stack, Box<StackPreview>),
    Continue { operation_id: String, branch_name: String },
    Skip { operation_id: String, branch_name: String },
    ConflictAgent { operation_id: String, branch_name: String },
    AcceptConflictAgent { operation_id: String, branch_name: String, run_id: AgentRunId },
    RejectConflictAgent { operation_id: String, branch_name: String, run_id: AgentRunId },
    Abort(String),
    Restore(String),
    RefreshCheckout(String),
    RecoverSubmission(String),
    Adopt(String, Option<String>),
    AdoptRemote { remote_name: String, branches: Vec<String> },
    Import(ForeignStackTool, Box<StackImportPreview>),
    Rename(Stack, String),
    Checkout(String),
    AdoptTip(Stack),
    OpenPullRequest(StackProviderBinding),
}

impl StackPlan {
    pub fn closes_form(&self) -> bool {
        matches!(self, Self::Rename(..))
    }

    pub fn done_line(&self) -> Option<String> {
        match self {
            Self::Reparent(plan) => {
                Some(copy::stack_reparented(&plan.edge.child_branch, &plan.upstream_branch))
            }
            _ => None,
        }
    }

    pub fn job(&self) -> &'static str {
        match self {
            Self::Preview(_, None) => copy::JOB_PREVIEWING_RESTACK,
            Self::Preview(_, Some(_)) => copy::JOB_PREVIEWING_SUBTREE_RESTACK,
            Self::PreviewSubmission(..) => copy::JOB_PREVIEWING_SUBMISSION,
            Self::Submit(_) => copy::JOB_SUBMITTING_STACK,
            Self::CheckUpstream(..) => copy::JOB_CHECKING_UPSTREAM,
            Self::Reparent(_) => copy::JOB_REPARENTING_STACK,
            Self::Apply(..) => copy::JOB_APPLYING_RESTACK,
            Self::Continue { .. } => copy::JOB_CONTINUING_RESTACK,
            Self::Skip { .. } => copy::JOB_SKIPPING_RESTACK,
            Self::ConflictAgent { .. } => copy::JOB_STARTING_CONFLICT_AGENT,
            Self::AcceptConflictAgent { .. } => copy::JOB_ACCEPTING_AGENT_PROPOSAL,
            Self::RejectConflictAgent { .. } => copy::JOB_REJECTING_AGENT_PROPOSAL,
            Self::Abort(_) => copy::JOB_ABORTING_RESTACK,
            Self::Restore(_) => copy::JOB_RESTORING_STACK,
            Self::RefreshCheckout(_) => copy::JOB_REFRESHING_CHECKOUT,
            Self::RecoverSubmission(_) => copy::JOB_RECOVERING_SUBMISSION,
            Self::Adopt(..) | Self::AdoptRemote { .. } => copy::JOB_ADOPTING_STACK,
            Self::Import(..) => copy::JOB_IMPORTING_STACKS,
            Self::Rename(..) => copy::JOB_RENAMING_STACK,
            Self::Checkout(_) => copy::JOB_CHECKING_OUT_STACK_BRANCH,
            Self::AdoptTip(_) => copy::JOB_ADOPTING_TIP,
            Self::OpenPullRequest(_) => copy::JOB_OPENING_STACK_PR,
        }
    }

    pub fn failure(&self) -> &'static str {
        match self {
            Self::Preview(..) => copy::STACK_PREVIEW_FAILED,
            Self::PreviewSubmission(..) => copy::STACK_SUBMISSION_PREVIEW_FAILED,
            Self::Submit(_) => copy::STACK_SUBMIT_FAILED,
            Self::CheckUpstream(..) => copy::STACK_UPSTREAM_CHECK_FAILED,
            Self::Reparent(_) => copy::STACK_REPARENT_FAILED,
            Self::Apply(..) => copy::STACK_APPLY_FAILED,
            Self::Continue { .. } => copy::STACK_CONTINUE_FAILED,
            Self::Skip { .. } => copy::STACK_SKIP_FAILED,
            Self::ConflictAgent { .. } => copy::STACK_CONFLICT_AGENT_FAILED,
            Self::AcceptConflictAgent { .. } => copy::STACK_AGENT_ACCEPT_FAILED,
            Self::RejectConflictAgent { .. } => copy::STACK_AGENT_REJECT_FAILED,
            Self::Abort(_) => copy::STACK_ABORT_FAILED,
            Self::Restore(_) => copy::STACK_RESTORE_FAILED,
            Self::RefreshCheckout(_) => copy::STACK_REFRESH_CHECKOUT_FAILED,
            Self::RecoverSubmission(_) => copy::STACK_RECOVER_FAILED,
            Self::Adopt(..) | Self::AdoptRemote { .. } => copy::STACK_ADOPT_FAILED,
            Self::Import(..) => copy::STACK_IMPORT_FAILED,
            Self::Rename(..) => copy::STACK_RENAME_FAILED,
            Self::Checkout(_) => copy::STACK_CHECKOUT_FAILED,
            Self::AdoptTip(_) => copy::STACK_ADOPT_TIP_FAILED,
            Self::OpenPullRequest(_) => copy::STACK_OPEN_PR_FAILED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackOutcome {
    Previewed(Box<StackPreview>),
    SubmissionPreviewed(Box<StackSubmissionPreview>),
    Submitted(Box<StackSubmissionReceipt>),
    Recovered,
    CheckoutsRefreshed(usize),
    Imported(Box<StackImportOutcome>),
    UpstreamChecked(Box<StackUpstreamMergeCheck>),
    PullRequestUrl(String),
    ConflictAgentStarted(AgentRunId),
    ConflictAgentSettled,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackRefusal {
    NoSelection,
    NoPreview,
    Rename,
    NoPause,
    NoWorktree,
    UnknownRow,
    AmbiguousAdopt,
    NoSubmission,
    NoUpstream,
    NoDiff,
    NoPullRequest,
    NoAdoptableTip,
    NoImportable,
    NoAgentProposal,
    RestoreRefused(StackRestorePointRefusal),
}

impl StackRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::NoSelection => copy::STACK_REFUSAL_NO_SELECTION,
            Self::NoPreview => copy::STACK_REFUSAL_NO_PREVIEW,
            Self::Rename => copy::STACK_REFUSAL_RENAME,
            Self::NoPause => copy::STACK_REFUSAL_NO_PAUSE,
            Self::NoWorktree => copy::STACK_REFUSAL_NO_WORKTREE,
            Self::UnknownRow => copy::STACK_REFUSAL_UNKNOWN_ROW,
            Self::AmbiguousAdopt => copy::STACK_REFUSAL_AMBIGUOUS_ADOPT,
            Self::NoSubmission => copy::STACK_REFUSAL_NO_SUBMISSION,
            Self::NoUpstream => copy::STACK_REFUSAL_NO_UPSTREAM,
            Self::NoDiff => copy::STACK_REFUSAL_NO_DIFF,
            Self::NoPullRequest => copy::STACK_REFUSAL_NO_PR,
            Self::NoAdoptableTip => copy::STACK_REFUSAL_NO_ADOPTABLE_TIP,
            Self::NoImportable => copy::STACK_REFUSAL_NO_IMPORTABLE,
            Self::NoAgentProposal => copy::STACK_REFUSAL_NO_AGENT_PROPOSAL,
            Self::RestoreRefused(reason) => restore_refusal_label(reason),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackEntry {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(StackAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackCandidateRow {
    pub title: Option<String>,
    pub author: Option<String>,
    pub numbers: Vec<u64>,
    pub branches: Vec<String>,
    pub detail: String,
    pub actions: Vec<(StackAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackRestoreRow {
    pub label: String,
    pub count: String,
    pub age: Option<String>,
    pub disclosure: String,
    pub expanded: bool,
    pub branches: Vec<String>,
    pub actions: Vec<(StackAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackCard {
    pub name: String,
    pub detail: String,
    pub status: Option<StackChip>,
    pub sync: Option<StackChip>,
    pub ci: Option<StackChip>,
    pub pull_requests: Vec<PullRequestRowView>,
    pub selected: bool,
    pub action: StackAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackCommitLine {
    pub short_oid: String,
    pub subject: String,
    pub action: StackAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackChip {
    pub label: String,
    pub tone: BadgeTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackBranchRow {
    pub label: String,
    pub detail: Option<String>,
    pub chips: Vec<StackChip>,
    pub actions: Vec<(StackAction, &'static str)>,
    pub focused: bool,
    pub select: StackAction,
    pub rail: RowRail,
    pub commits: Vec<StackCommitLine>,
    pub more_commits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackOverviewGroup {
    pub title: &'static str,
    pub chips: Vec<StackChip>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackTitle {
    pub name: String,
    pub provenance: StackChip,
    pub updated: String,
    pub subtitle: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackTableRow {
    pub number: String,
    pub rail: RowRail,
    pub title: String,
    pub branch: String,
    pub here: bool,
    pub pull_request: StackChip,
    pub linked: Option<PullRequestRowView>,
    pub open_pull_request: Option<StackAction>,
    pub ci: StackChip,
    pub sync: StackChip,
    pub focused: bool,
    pub paused: bool,
    pub select: StackAction,
    pub fold: Option<StackFold>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFold {
    pub collapsed: bool,
    pub toggle: StackAction,
    pub hidden: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackTrunkRow {
    pub branch: String,
    pub rail: RowRail,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackGrid {
    pub headers: &'static [&'static str],
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackGraphRow {
    pub depth: usize,
    pub label: String,
    pub tone: BadgeTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackPreviewGraph {
    pub heading: &'static str,
    pub rows: Vec<StackGraphRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackInspector {
    pub title: String,
    pub branch: String,
    pub gate: Option<StackChip>,
    pub pull_request: String,
    pub checkout: Option<StackAction>,
    pub open_pull_request: Option<StackAction>,
    pub fields: Vec<InspectorField>,
    pub order: Vec<StackOrderRow>,
    pub position: String,
    pub can_previous: bool,
    pub can_next: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackOrderRow {
    pub number: String,
    pub branch: String,
    pub selected: bool,
    pub select: StackAction,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackEmpty {
    pub title: &'static str,
    pub detail: &'static str,
    pub can_import: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackSections {
    pub empty: StackEmpty,
    pub title: Option<StackTitle>,
    pub mode: StackMode,
    pub menu_open: bool,
    pub out_of_sync: usize,
    pub stacks: Vec<StackCard>,
    pub table: Vec<StackTableRow>,
    pub overview: Vec<StackOverviewGroup>,
    pub trunk: Option<StackTrunkRow>,
    pub submission: StackGrid,
    pub inspector: Option<StackInspector>,
    pub branches: Vec<StackBranchRow>,
    pub preview: StackGrid,
    pub preview_summary: Vec<StackChip>,
    pub preview_graphs: Vec<StackPreviewGraph>,
    pub preview_collapses: Vec<String>,
    pub submission_projection: Vec<String>,
    pub submission_actions: Vec<String>,
    pub next_steps: Vec<String>,
    pub operations: Vec<StackEntry>,
    pub pauses: Vec<StackEntry>,
    pub pause_detail: Vec<StackEntry>,
    pub steps: Vec<StackEntry>,
    pub clean_up: Vec<StackEntry>,
    pub candidates: Vec<StackCandidateRow>,
    pub candidate_overflow: Option<String>,
    pub rejected: Vec<StackEntry>,
    pub import_review: Vec<StackEntry>,
    pub restore_points: Vec<StackRestoreRow>,
    pub restore_overflow: Option<String>,
    pub restores_loaded: bool,
    pub attention: Vec<StackEntry>,
    pub recoveries: Vec<StackEntry>,
    pub show_recoveries: bool,
    pub upstream_matched: StackGrid,
    pub upstream_unmatched: StackGrid,
    pub can_preview: bool,
    pub can_apply: bool,
    pub can_submit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackBody {
    Idle,
    Unavailable(RepositoryUnavailableReason),
    Sections(Box<StackSections>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Apply(Box<Stack>, Box<StackPreview>),
    Abort(String),
    Restore(String, String),
    RefreshCheckout(String, String),
    Submit(Box<StackSubmissionPreview>),
    Import(ForeignStackTool, Box<StackImportPreview>),
}

#[derive(Debug, Default)]
pub struct StackModel {
    data: Option<StackPanelData>,
    imports: Vec<StackImportOffer>,
    imports_detected: bool,
    import_review: Option<usize>,
    preview: Option<StackPreview>,
    submission: Option<StackSubmissionPreview>,
    submission_preview_target: Option<String>,
    upstream: Option<StackUpstreamMergeCheck>,
    upstream_review: bool,
    upstream_scan_rounds: usize,
    pending_scan_rounds: usize,
    name_draft: String,
    renaming: Option<StackId>,
    pending: Option<Pending>,
    expanded: Vec<String>,
    expanded_restores: Vec<String>,
    expanded_operations: Vec<String>,
    collapsed: Vec<String>,
    all_restores: bool,
    all_candidates: bool,
    show_recoveries: bool,
    menu_open: bool,
    mode: StackMode,
    focus: Option<String>,
    pause_choice: Option<(String, String)>,
    agent_lane: AgentLane,
    agent_track: Option<AgentTrack>,
    reported_failures: Vec<String>,
    warned_trunks: Vec<String>,
    warned_unsupported: Vec<String>,
    refreshed_at: Option<i64>,
    restores_loaded: bool,
    gate: LoadGate,
}

fn moved_branches(preview: &StackImportPreview) -> Vec<&str> {
    preview
        .membership_choices
        .iter()
        .filter(|choice| choice.keep == StackMembershipKeep::Imported)
        .map(|choice| choice.branch_name.as_str())
        .collect()
}

fn import_summary_entry(
    offer: &StackImportOffer,
    actions: Vec<(StackAction, &'static str)>,
) -> StackEntry {
    StackEntry {
        label: copy::stack_import_heading(offer.tool),
        detail: offer.preview.snapshot.location.clone(),
        actions,
    }
}

fn note_entry(label: String, detail: String) -> StackEntry {
    StackEntry { label, detail, actions: Vec::new() }
}

fn membership_entry(index: usize, choice: &StackMembershipChoice) -> StackEntry {
    let (keep, flip) = match choice.keep {
        StackMembershipKeep::Existing => {
            (copy::STACK_MEMBERSHIP_EXISTING, copy::STACK_ACTION_KEEP_IMPORTED)
        }
        StackMembershipKeep::Imported => {
            (copy::STACK_MEMBERSHIP_IMPORTED, copy::STACK_ACTION_KEEP_EXISTING)
        }
    };
    StackEntry {
        label: choice.branch_name.clone(),
        detail: copy::stack_membership_detail(
            keep,
            choice.existing_stack_id.as_str(),
            choice.imported_stack_id.as_str(),
        ),
        actions: vec![(StackAction::ToggleMembership(index), flip)],
    }
}

fn distinct_branches(choices: &[StackMembershipChoice]) -> usize {
    let mut names: Vec<&str> = choices.iter().map(|choice| choice.branch_name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names.len()
}

fn candidate_row(
    index: usize,
    candidate: &shared_types::StackDiscoveryCandidate,
) -> StackCandidateRow {
    let branches: Vec<String> = std::iter::once(candidate.stack.trunk_branch.as_str())
        .chain(candidate.stack.nodes.iter().map(|node| node.branch_name.as_str()))
        .map(str::to_owned)
        .collect();
    let overlaps: Vec<&str> =
        candidate.overlapping_stack_ids.iter().map(|id| id.as_str()).collect();
    let (detail, actions) = match overlaps.is_empty() {
        true => (String::new(), vec![(StackAction::Adopt(index), copy::STACK_ACTION_ADOPT)]),
        false => (
            copy::stack_candidate_overlap(&overlaps.join(copy::STACK_BRANCH_SEPARATOR)),
            match overlaps.len() <= copy::STACK_CANDIDATE_MAX_ADOPT_OVERLAPS {
                true => vec![(StackAction::Adopt(index), copy::STACK_ACTION_ADOPT_INTO)],
                false => Vec::new(),
            },
        ),
    };
    let title = branches.last().cloned();
    StackCandidateRow { title, author: None, numbers: Vec::new(), branches, detail, actions }
}

pub struct RemoteStackNotice {
    pub code: String,
    pub detail: String,
}

pub fn remote_stack_notice(gap: &RemoteStackGap) -> RemoteStackNotice {
    let (code, detail) = match gap {
        RemoteStackGap::Unlinked(reason) => (
            format!("{}:{reason:?}", copy::STACK_REMOTE_CODE_UNLINKED),
            super::not_linked_line(*reason).to_owned(),
        ),
        RemoteStackGap::AmbiguousRemotes => {
            (copy::STACK_REMOTE_CODE_AMBIGUOUS.to_owned(), copy::STACK_REMOTE_AMBIGUOUS.to_owned())
        }
        RemoteStackGap::CacheNotSynced => (
            copy::STACK_REMOTE_CODE_NOT_SYNCED.to_owned(),
            copy::STACK_REMOTE_NOT_SYNCED.to_owned(),
        ),
        RemoteStackGap::CacheIncomplete => (
            copy::STACK_REMOTE_CODE_INCOMPLETE.to_owned(),
            copy::STACK_REMOTE_INCOMPLETE.to_owned(),
        ),
        RemoteStackGap::Failed(detail) => {
            (copy::STACK_REMOTE_CODE_FAILED.to_owned(), detail.clone())
        }
    };
    RemoteStackNotice { code, detail }
}

fn remote_candidate_row(index: usize, stack: &RemoteStack) -> StackCandidateRow {
    let branches = std::iter::once(stack.trunk_branch.as_str())
        .chain(stack.branches.iter().map(|branch| branch.branch_name.as_str()))
        .map(str::to_owned)
        .collect();
    let authors: BTreeSet<&str> =
        stack.branches.iter().filter_map(|branch| branch.author.as_deref()).collect();
    StackCandidateRow {
        title: stack.branches.last().map(|branch| branch.title.clone()),
        author: (!authors.is_empty())
            .then(|| authors.into_iter().collect::<Vec<_>>().join(copy::STACK_BRANCH_SEPARATOR)),
        numbers: stack
            .branches
            .iter()
            .filter_map(|branch| u64::try_from(branch.number).ok())
            .collect(),
        branches,
        detail: copy::stack_remote_detail(stack.branches.len()),
        actions: vec![
            (StackAction::AdoptRemote(index), copy::STACK_ACTION_ADOPT),
            (StackAction::CheckoutRemote(index), copy::STACK_ACTION_CHECKOUT_REMOTE),
        ],
    }
}

fn outcome_label(outcome: &StackNodeOutcome) -> &'static str {
    match outcome {
        StackNodeOutcome::InSync => copy::STACK_OUTCOME_IN_SYNC,
        StackNodeOutcome::ParentMoved { .. } => copy::STACK_OUTCOME_PARENT_MOVED,
        StackNodeOutcome::TipMovedExternally => copy::STACK_OUTCOME_TIP_MOVED,
        StackNodeOutcome::ParentMovedAndTipMovedExternally { .. } => copy::STACK_OUTCOME_BOTH_MOVED,
        StackNodeOutcome::ParentMerged { .. } => copy::STACK_OUTCOME_PARENT_MERGED,
        StackNodeOutcome::Conflicted => copy::STACK_OUTCOME_CONFLICTED,
        StackNodeOutcome::Orphaned => copy::STACK_OUTCOME_ORPHANED,
        StackNodeOutcome::JoinBlocked { .. } => copy::STACK_OUTCOME_JOIN_BLOCKED,
    }
}

fn verdict_label(verdict: StackNodePreviewVerdict) -> &'static str {
    match verdict {
        StackNodePreviewVerdict::Unchanged => copy::STACK_VERDICT_UNCHANGED,
        StackNodePreviewVerdict::Clean => copy::STACK_VERDICT_CLEAN,
        StackNodePreviewVerdict::AutoResolved => copy::STACK_VERDICT_AUTO_RESOLVED,
        StackNodePreviewVerdict::NeedsResolution => copy::STACK_VERDICT_NEEDS_RESOLUTION,
        StackNodePreviewVerdict::JoinTreeDiverged => copy::STACK_VERDICT_JOIN_DIVERGED,
        StackNodePreviewVerdict::BlockedByUpstreamConflict => copy::STACK_VERDICT_BLOCKED,
    }
}

fn unavailable_label(reason: StackBranchUnavailable) -> &'static str {
    match reason {
        StackBranchUnavailable::MissingBranch => copy::STACK_UNAVAILABLE_MISSING_BRANCH,
        StackBranchUnavailable::MissingParent => copy::STACK_UNAVAILABLE_MISSING_PARENT,
        StackBranchUnavailable::NoCommonAncestor => copy::STACK_UNAVAILABLE_NO_ANCESTOR,
    }
}

fn pull_request_label(state: &PrQueryState) -> &'static str {
    match state {
        PrQueryState::Open => copy::STACK_PR_OPEN,
        PrQueryState::Merged => copy::STACK_PR_MERGED,
        PrQueryState::Closed => copy::STACK_PR_CLOSED,
        PrQueryState::Locked => copy::STACK_PR_LOCKED,
    }
}

pub(super) fn review_label(decision: PrReviewDecision) -> &'static str {
    match decision {
        PrReviewDecision::Approved => copy::STACK_REVIEW_APPROVED,
        PrReviewDecision::ChangesRequested => copy::STACK_REVIEW_CHANGES,
        PrReviewDecision::ReviewRequired => copy::STACK_REVIEW_REQUIRED,
    }
}

fn operation_state_label(state: &StackOperationState) -> &'static str {
    match state {
        StackOperationState::Planned => copy::STACK_OPERATION_PLANNED,
        StackOperationState::Running => copy::STACK_OPERATION_RUNNING,
        StackOperationState::Paused { .. } => copy::STACK_OPERATION_PAUSED,
        StackOperationState::Completed => copy::STACK_OPERATION_COMPLETED,
        StackOperationState::Aborted => copy::STACK_OPERATION_ABORTED,
        StackOperationState::Failed { .. } => copy::STACK_OPERATION_FAILED,
    }
}

fn operation_kind_label(kind: StackOperationKind) -> &'static str {
    match kind {
        StackOperationKind::Restack => copy::STACK_KIND_RESTACK,
        StackOperationKind::Submit => copy::STACK_KIND_SUBMIT,
        StackOperationKind::Import => copy::STACK_KIND_IMPORT,
    }
}

pub(super) fn pause_reason_label(reason: StackPauseReason) -> &'static str {
    match reason {
        StackPauseReason::Conflict => copy::STACK_PAUSE_CONFLICT,
        StackPauseReason::JoinTreeDiverged => copy::STACK_PAUSE_JOIN,
        StackPauseReason::Cancelled => copy::STACK_PAUSE_CANCELLED,
    }
}

fn joined(parts: Vec<String>) -> String {
    parts.join(copy::STACK_DETAIL_SEPARATOR)
}

fn outcome_tone(outcome: Option<&StackNodeOutcome>) -> BadgeTone {
    match outcome {
        None => BadgeTone::Neutral,
        Some(StackNodeOutcome::InSync) => BadgeTone::Success,
        Some(StackNodeOutcome::TipMovedExternally) => BadgeTone::Info,
        Some(
            StackNodeOutcome::ParentMoved { .. }
            | StackNodeOutcome::ParentMovedAndTipMovedExternally { .. }
            | StackNodeOutcome::ParentMerged { .. },
        ) => BadgeTone::Warning,
        Some(
            StackNodeOutcome::Conflicted
            | StackNodeOutcome::Orphaned
            | StackNodeOutcome::JoinBlocked { .. },
        ) => BadgeTone::Danger,
    }
}

fn pull_request_tone(state: &PrQueryState) -> BadgeTone {
    match state {
        PrQueryState::Open => BadgeTone::Success,
        PrQueryState::Merged => BadgeTone::Info,
        PrQueryState::Closed => BadgeTone::Danger,
        PrQueryState::Locked => BadgeTone::Neutral,
    }
}

pub(super) fn review_tone(decision: PrReviewDecision) -> BadgeTone {
    match decision {
        PrReviewDecision::Approved => BadgeTone::Success,
        PrReviewDecision::ChangesRequested => BadgeTone::Danger,
        PrReviewDecision::ReviewRequired => BadgeTone::Warning,
    }
}

fn chip(label: impl Into<String>, tone: BadgeTone) -> StackChip {
    StackChip { label: label.into(), tone }
}

fn branch_chips(
    node: &StackNode,
    summary: Option<&StackBranchSummary>,
    outcome: Option<&StackNodeOutcome>,
) -> Vec<StackChip> {
    let state = match outcome {
        Some(outcome) => outcome_label(outcome),
        None => copy::STACK_OUTCOME_UNKNOWN,
    };
    let mut chips = vec![chip(state, outcome_tone(outcome))];
    match live_pull_request(summary) {
        Some(request) if node.provider_binding.is_some() => {
            chips.push(chip(pull_request_label(&request.state), pull_request_tone(&request.state)));
            chips.extend(
                request
                    .review_decision
                    .map(|decision| chip(review_label(decision), review_tone(decision))),
            );
            chips.extend(request.ci_status.as_deref().map(ci_chip));
        }
        _ => chips.push(pull_request_pill(node, summary)),
    }
    chips
}

fn tip_adoptable(summary: Option<&StackBranchSummary>, outcome: Option<&StackNodeOutcome>) -> bool {
    summary.is_some_and(|summary| summary.can_adopt_tip && summary.tip_oid.is_some())
        && matches!(
            outcome,
            Some(
                StackNodeOutcome::TipMovedExternally
                    | StackNodeOutcome::ParentMovedAndTipMovedExternally { .. }
            )
        )
}

fn live_pull_request(summary: Option<&StackBranchSummary>) -> Option<&StackBranchPullRequest> {
    summary
        .filter(|summary| summary.unavailable.is_none())
        .and_then(|summary| summary.pull_request.as_ref())
        .filter(|request| !request.stale)
}

fn pull_request_pill(node: &StackNode, summary: Option<&StackBranchSummary>) -> StackChip {
    let Some(binding) = &node.provider_binding else {
        return chip(copy::STACK_NO_PR, BadgeTone::Neutral);
    };
    match live_pull_request(summary) {
        Some(request) => chip(
            copy::stack_pull_request_chip(binding.change_request_number),
            table_pull_request_tone(request),
        ),
        None => chip(copy::STACK_PR_UNAVAILABLE, BadgeTone::Warning),
    }
}

fn table_pull_request_tone(request: &StackBranchPullRequest) -> BadgeTone {
    let ci_passed = request.ci_status.as_deref().map(ci_state) == Some(CiState::Success);
    match request.state {
        PrQueryState::Open if !ci_passed => BadgeTone::Neutral,
        _ => pull_request_tone(&request.state),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CiState {
    Success,
    Failure,
    Neutral,
    Running,
    Pending,
    Unknown,
}

pub(super) fn ci_state(status: &str) -> CiState {
    if CHECK_SUCCESS_STATES.contains(&status) {
        CiState::Success
    } else if CHECK_FAILURE_STATES.contains(&status) {
        CiState::Failure
    } else if CHECK_NEUTRAL_STATES.contains(&status) {
        CiState::Neutral
    } else if PIPELINE_RUNNING_STATES.contains(&status) {
        CiState::Running
    } else if PIPELINE_PENDING_STATES.contains(&status) {
        CiState::Pending
    } else {
        CiState::Unknown
    }
}

fn ci_chip(status: &str) -> StackChip {
    match ci_state(status) {
        CiState::Success => chip(copy::REVIEW_CHECK_PASSED, BadgeTone::Success),
        CiState::Failure => chip(copy::REVIEW_CHECK_FAILED, BadgeTone::Danger),
        CiState::Neutral => chip(copy::REVIEW_CHECK_NEUTRAL, BadgeTone::Neutral),
        CiState::Running => chip(copy::REVIEW_CHECK_RUNNING, BadgeTone::Info),
        CiState::Pending => chip(copy::STACK_CI_PENDING, BadgeTone::Neutral),
        CiState::Unknown => chip(copy::STACK_CI_UNKNOWN, BadgeTone::Neutral),
    }
}

fn ci_cell(summary: Option<&StackBranchSummary>) -> StackChip {
    match live_pull_request(summary).and_then(|request| request.ci_status.as_deref()) {
        Some(status) => ci_chip(status),
        None => chip(copy::STACK_CI_NONE, BadgeTone::Neutral),
    }
}

fn linked_pull_request<'a>(
    node: &StackNode,
    rows: &'a [PullRequestRowView],
) -> Option<&'a PullRequestRowView> {
    rows.iter().filter(|row| row.is_open()).find(|row| {
        row.head.as_ref().is_some_and(|head| head.branch == node.branch_name)
            || node
                .provider_binding
                .as_ref()
                .is_some_and(|binding| binding.change_request_number == row.number)
    })
}

fn linked_ci(row: &PullRequestRowView) -> Option<StackChip> {
    let ci = row.detail.ci.as_ref()?;
    let counts = ci.counts?;
    Some(chip(copy::stack_ci_count(counts.passed, counts.failed, counts.pending), ci.tone))
}

fn aggregate_ci(rows: &[&PullRequestRowView]) -> Option<StackChip> {
    let tones: Vec<BadgeTone> =
        rows.iter().filter_map(|row| row.detail.ci.as_ref().map(|ci| ci.tone)).collect();
    if tones.is_empty() {
        return None;
    }
    Some(if tones.iter().any(|tone| matches!(tone, BadgeTone::Danger | BadgeTone::Critical)) {
        chip(copy::REVIEW_CHECK_FAILED, BadgeTone::Danger)
    } else if tones.iter().all(|tone| matches!(tone, BadgeTone::Success)) {
        chip(copy::REVIEW_CHECK_PASSED, BadgeTone::Success)
    } else {
        chip(copy::REVIEW_CHECK_RUNNING, BadgeTone::Info)
    })
}

fn out_of_sync(data: &StackPanelData) -> usize {
    data.reconciliations
        .iter()
        .filter(|row| {
            matches!(
                row.outcome,
                StackNodeOutcome::ParentMoved { .. }
                    | StackNodeOutcome::ParentMovedAndTipMovedExternally { .. }
            )
        })
        .count()
}

fn sync_summary(data: &StackPanelData) -> Option<StackChip> {
    let outcomes: Vec<&StackNodeOutcome> =
        data.reconciliations.iter().map(|row| &row.outcome).collect();
    if outcomes.is_empty() {
        return None;
    }
    Some(if outcomes.iter().all(|outcome| matches!(outcome, StackNodeOutcome::InSync)) {
        chip(copy::STACK_OUTCOME_IN_SYNC, BadgeTone::Success)
    } else if outcomes
        .iter()
        .any(|outcome| matches!(outcome, StackNodeOutcome::ParentMerged { .. }))
    {
        chip(copy::STACK_SYNC_BEHIND_MAIN, BadgeTone::Warning)
    } else {
        chip(copy::STACK_OUTCOME_PARENT_MOVED, BadgeTone::Warning)
    })
}

fn sync_chip(outcome: Option<&StackNodeOutcome>) -> StackChip {
    match outcome {
        Some(outcome) => chip(outcome_label(outcome), outcome_tone(Some(outcome))),
        None => chip(copy::STACK_OUTCOME_UNKNOWN, BadgeTone::Neutral),
    }
}

fn layer_title(node: &StackNode, summary: Option<&StackBranchSummary>) -> String {
    match summary.and_then(|summary| summary.commits.first()) {
        Some(commit) => commit.subject.clone(),
        None => node.branch_name.clone(),
    }
}

fn branch_detail(summary: Option<&StackBranchSummary>) -> Option<String> {
    let summary = summary?;
    let mut parts = vec![
        summary.parent_branch.clone(),
        copy::stack_ahead_behind(summary.ahead, summary.behind),
        copy::stack_diffstat(summary.files_changed, summary.additions, summary.deletions),
    ];
    if summary.checked_out {
        parts.push(copy::STACK_CHECKED_OUT.to_owned());
    }
    if let Some(reason) = summary.unavailable {
        parts.push(unavailable_label(reason).to_owned());
    }
    Some(joined(parts))
}

fn restore_refusal_label(reason: StackRestorePointRefusal) -> &'static str {
    match reason {
        StackRestorePointRefusal::InvalidRef => copy::STACK_REFUSED_INVALID_REF,
        StackRestorePointRefusal::OperationUnavailable => copy::STACK_REFUSED_OPERATION_UNAVAILABLE,
        StackRestorePointRefusal::StackUnavailable => copy::STACK_REFUSED_STACK_UNAVAILABLE,
        StackRestorePointRefusal::OperationMismatch => copy::STACK_REFUSED_OPERATION_MISMATCH,
        StackRestorePointRefusal::OperationUnfinished => copy::STACK_REFUSED_OPERATION_UNFINISHED,
        StackRestorePointRefusal::OperationInFlight => copy::STACK_REFUSED_OPERATION_IN_FLIGHT,
        StackRestorePointRefusal::StackChanged => copy::STACK_REFUSED_STACK_CHANGED,
        StackRestorePointRefusal::PointMissing => copy::STACK_REFUSED_POINT_MISSING,
        StackRestorePointRefusal::BranchMissing => copy::STACK_REFUSED_BRANCH_MISSING,
        StackRestorePointRefusal::TipDiverged => copy::STACK_REFUSED_TIP_DIVERGED,
        StackRestorePointRefusal::CheckoutStale => copy::STACK_REFUSED_CHECKOUT_STALE,
        StackRestorePointRefusal::CheckoutStaleUnrefreshable => {
            copy::STACK_REFUSED_CHECKOUT_STALE_UNREFRESHABLE
        }
        StackRestorePointRefusal::CheckoutMissing => copy::STACK_REFUSED_CHECKOUT_MISSING,
        StackRestorePointRefusal::AlreadyApplied => copy::STACK_REFUSED_ALREADY_APPLIED,
    }
}

fn restore_name(data: &StackPanelData, point: &StackRestorePoint) -> String {
    let named = point
        .stack_id
        .as_ref()
        .and_then(|id| data.listing.stacks.iter().find(|stack| stack.id == *id));
    match (named, point.branches.first()) {
        (Some(stack), _) => stack_label(stack),
        (None, Some(first)) => {
            copy::stack_restore_removed_stack(&first.branch_name, point.branches.len() - 1)
        }
        (None, None) => copy::STACK_RESTORE_REMOVED_STACK.to_owned(),
    }
}

fn restore_label(data: &StackPanelData, point: &StackRestorePoint) -> String {
    copy::stack_restore_label(&restore_name(data, point))
}

fn restore_row_label(data: &StackPanelData, point: &StackRestorePoint, now: i64) -> String {
    let name = restore_name(data, point);
    match point.written_at_unix_ms {
        Some(written) => {
            copy::stack_restore_timed_label(&relative_long(now, written / MILLIS_PER_SECOND), &name)
        }
        None => copy::stack_restore_untimed_label(&short_oid(point.operation_id.as_str()), &name),
    }
}

fn restore_entry(
    index: usize,
    data: &StackPanelData,
    point: &StackRestorePoint,
    now: i64,
    expanded: bool,
    latest: bool,
) -> StackRestoreRow {
    let mut actions = Vec::new();
    if latest {
        actions.push((StackAction::Restore(index), copy::STACK_ACTION_RESTORE));
        if matches!(
            point.status,
            StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::CheckoutStale }
        ) {
            actions
                .push((StackAction::RefreshCheckout(index), copy::STACK_ACTION_REFRESH_CHECKOUT));
        }
    }
    let operation = all_operations(data).find(|operation| operation.id == point.operation_id);
    let branches = point
        .branches
        .iter()
        .map(|branch| {
            format!("{}{}{}", branch.branch_name, copy::SPACED_ARROW, short_oid(&branch.target_oid))
        })
        .collect();
    StackRestoreRow {
        label: restore_row_label(data, point, now),
        count: copy::stack_branch_count(point.branches.len()),
        age: Some(joined(
            operation
                .map(|operation| {
                    copy::stack_operation_chip(
                        operation_kind_label(operation.kind),
                        operation_state_label(&operation.state),
                    )
                })
                .into_iter()
                .chain([short_oid(point.operation_id.as_str())])
                .chain(point.branches.first().map(|branch| short_oid(&branch.target_oid)))
                .collect(),
        )),
        disclosure: copy::stack_restore_show_branches(point.branches.len()),
        expanded,
        branches: if expanded { branches } else { Vec::new() },
        actions,
    }
}

fn operation_entry(
    index: usize,
    operation: &StackOperation,
    expanded: Option<Option<String>>,
) -> StackEntry {
    let mut parts = vec![operation_state_label(&operation.state).to_owned()];
    let mut actions = Vec::new();
    match &operation.state {
        StackOperationState::Paused { pauses } => {
            for pause in pauses {
                parts.push(format!("{} ({})", pause.branch_name, pause_reason_label(pause.reason)));
            }
            actions.push((StackAction::Continue(index), copy::STACK_ACTION_CONTINUE));
            actions.push((StackAction::Skip(index), copy::STACK_ACTION_SKIP));
            actions.push((StackAction::Abort(index), copy::STACK_ACTION_ABORT));
        }
        StackOperationState::Failed { .. } => {
            if operation.kind == StackOperationKind::Restack {
                actions.push((StackAction::Abort(index), copy::STACK_ACTION_ABORT));
            }
        }
        StackOperationState::Planned | StackOperationState::Running => {
            actions.push((StackAction::Abort(index), copy::STACK_ACTION_ABORT));
        }
        StackOperationState::Completed | StackOperationState::Aborted => {}
    }
    if has_recoverable_submission(operation) {
        actions.push((StackAction::Recover(index), copy::STACK_ACTION_RECOVER));
    }
    if operation.kind == StackOperationKind::Submit
        && operation.steps.iter().any(|step| step.state == StackStepState::Uncertain)
    {
        parts.push(copy::STACK_SUBMIT_UNCERTAIN_GUIDANCE.to_owned());
    }
    let branches = operation_branches(operation);
    if !branches.is_empty() {
        let label = match expanded {
            Some(_) => copy::STACK_HIDE_BRANCHES,
            None => copy::STACK_SHOW_BRANCHES,
        };
        actions.push((StackAction::ToggleOperation(index), label));
    }
    if let Some(restore) = expanded {
        parts.push(
            branches
                .iter()
                .map(|(name, tier)| match tier {
                    Some(tier) => format!("{name} ({})", tier_label(*tier)),
                    None => (*name).to_owned(),
                })
                .collect::<Vec<_>>()
                .join(copy::STACK_BRANCH_SEPARATOR),
        );
        parts.extend(restore);
    }
    StackEntry {
        label: operation_kind_label(operation.kind).to_owned(),
        detail: joined(parts),
        actions,
    }
}

fn operation_branches(operation: &StackOperation) -> Vec<(&str, Option<StackResolutionTier>)> {
    let mut names: Vec<(&str, Option<StackResolutionTier>)> = Vec::new();
    for step in &operation.steps {
        if matches!(step.action, StackStepAction::RefUpdate { .. })
            && !names.iter().any(|(name, _)| *name == step.branch_name)
        {
            let tier = (step.state != StackStepState::Skipped).then_some(step.resolution).flatten();
            names.push((&step.branch_name, tier));
        }
    }
    names
}

fn newest_restores(data: &StackPanelData) -> Vec<(usize, &StackRestorePoint)> {
    let mut points: Vec<_> = data.restore_points.iter().enumerate().collect();
    points.sort_by_key(|(index, point)| (std::cmp::Reverse(point.written_at_unix_ms), *index));
    points
}

fn recovery_entries(data: &StackPanelData) -> Vec<StackEntry> {
    let unfinished =
        data.operations.iter().map(|operation| (copy::STACK_RECOVERY_UNFINISHED, operation));
    let recoverable = data
        .recoverable_operations
        .iter()
        .map(|operation| (copy::STACK_RECOVERY_NEEDED, operation));
    unfinished
        .chain(recoverable)
        .map(|(group, operation)| {
            let position =
                data.listing.stacks.iter().position(|stack| stack.id == operation.stack_id);
            let label = match position {
                Some(index) => stack_label(&data.listing.stacks[index]),
                None => copy::STACK_RECOVERY_STACK_MISSING.to_owned(),
            };
            StackEntry {
                label,
                detail: joined(vec![
                    group.to_owned(),
                    operation_kind_label(operation.kind).to_owned(),
                ]),
                actions: position
                    .map(|index| (StackAction::Select(index), copy::STACK_ACTION_OPEN))
                    .into_iter()
                    .collect(),
            }
        })
        .collect()
}

fn join_gate(stack: &Stack, branch: &str, outcome: Option<&StackNodeOutcome>) -> Option<StackChip> {
    if !stack.edges.iter().any(|edge| edge.child_branch == branch && !edge.primary) {
        return None;
    }
    match outcome? {
        StackNodeOutcome::Orphaned => None,
        StackNodeOutcome::JoinBlocked { .. } => {
            Some(chip(copy::STACK_OUTCOME_JOIN_BLOCKED, BadgeTone::Danger))
        }
        _ => Some(chip(copy::STACK_JOIN_READY, BadgeTone::Success)),
    }
}

fn pruned(
    stack: &Stack,
    hidden: &BTreeSet<String>,
) -> (Vec<StackNode>, Vec<StackEdge>, Vec<usize>) {
    let kept: Vec<usize> = (0..stack.nodes.len())
        .filter(|index| !hidden.contains(&stack.nodes[*index].branch_name))
        .collect();
    let nodes = kept.iter().map(|index| stack.nodes[*index].clone()).collect();
    let edges = stack
        .edges
        .iter()
        .filter(|edge| {
            !hidden.contains(&edge.child_branch) && !hidden.contains(&edge.parent_branch)
        })
        .cloned()
        .collect();
    (nodes, edges, kept)
}

fn has_recoverable_submission(operation: &StackOperation) -> bool {
    let mut uncertain =
        operation.steps.iter().filter(|step| step.state == StackStepState::Uncertain);
    let recoverable = matches!(
        uncertain.next().map(|step| &step.action),
        Some(
            StackStepAction::LeasePush { .. }
                | StackStepAction::CreateChangeRequest { .. }
                | StackStepAction::SubmissionRetargetBase { .. }
        )
    );
    recoverable
        && uncertain.next().is_none()
        && operation.kind == StackOperationKind::Submit
        && matches!(operation.state, StackOperationState::Failed { .. })
}

fn action_branch(action: &StackSubmissionAction) -> &str {
    match action {
        StackSubmissionAction::LeasePush { layer, .. } => &layer.branch_name,
        StackSubmissionAction::CreateChangeRequest { branch_name, .. }
        | StackSubmissionAction::RetargetBase { branch_name, .. }
        | StackSubmissionAction::UnstackPullRequest { branch_name, .. }
        | StackSubmissionAction::AddToNativeStack { branch_name, .. } => branch_name,
        StackSubmissionAction::CreateNativeStack { .. } => copy::STACK_SUBMIT_NATIVE_STACK,
    }
}

fn action_branches(actions: &[StackSubmissionAction]) -> Vec<&str> {
    actions.iter().map(action_branch).collect()
}

pub fn submission_notice(receipt: &StackSubmissionReceipt) -> Option<(&'static str, String)> {
    match &receipt.outcome {
        StackSubmissionOutcome::Completed => None,
        StackSubmissionOutcome::Rejected {
            first_rejection,
            inconsistent_provider_bindings,
            unattempted_actions,
        } => {
            let first = match first_rejection {
                StackSubmissionRejection::LeasePush { layer, .. } => {
                    format!("{} ({})", layer.branch_name, copy::STACK_SUBMIT_LEASE_REJECTED)
                }
                StackSubmissionRejection::Provider { action } => {
                    format!("{} ({})", action_branch(action), copy::STACK_SUBMIT_PROVIDER_REJECTED)
                }
            };
            let numbers: Vec<u64> = inconsistent_provider_bindings
                .iter()
                .map(|binding| binding.change_request_number)
                .collect();
            Some((
                copy::STACK_SUBMIT_REJECTED,
                copy::stack_submission_rejected_detail(
                    &first,
                    &numbers,
                    &action_branches(unattempted_actions),
                ),
            ))
        }
        StackSubmissionOutcome::Uncertain { delivery } => Some((
            copy::STACK_SUBMIT_UNCERTAIN,
            copy::stack_submission_uncertain_detail(
                action_branch(&delivery.uncertain_action),
                &action_branches(&delivery.confirmed_actions),
                &action_branches(&delivery.unattempted_actions),
            ),
        )),
    }
}

pub fn import_issues(outcome: &StackImportOutcome) -> Option<String> {
    let issues: Vec<String> = outcome
        .verification_issues
        .iter()
        .map(|issue| {
            copy::stack_import_issue(
                &issue.hint.branch_name,
                issue.hint.change_request_number,
                issue.reason,
            )
        })
        .collect();
    (!issues.is_empty()).then(|| issues.join("; "))
}

fn primary_parent<'a>(stack: &'a Stack, branch: &str) -> Option<&'a StackEdge> {
    stack.edges.iter().find(|edge| edge.primary && edge.child_branch == branch)
}

fn fork_point(stack: &Stack, branch: &str) -> Option<String> {
    primary_parent(stack, branch).map(|edge| short_oid(&edge.fork_oid))
}

fn child_count(stack: &Stack, branch: &str) -> usize {
    stack.edges.iter().filter(|edge| edge.primary && edge.parent_branch == branch).count()
}

fn primary_children(stack: &Stack) -> BTreeMap<&str, Vec<&str>> {
    let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in stack.edges.iter().filter(|edge| edge.primary) {
        children.entry(edge.parent_branch.as_str()).or_default().push(edge.child_branch.as_str());
    }
    children
}

fn descendants<'a>(
    children: &BTreeMap<&'a str, Vec<&'a str>>,
    branch: &'a str,
) -> BTreeSet<&'a str> {
    let mut pending = vec![branch];
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    while let Some(parent) = pending.pop() {
        for child in children.get(parent).into_iter().flatten() {
            if seen.insert(*child) {
                pending.push(*child);
            }
        }
    }
    seen
}

fn hidden_branches(stack: &Stack, collapsed: &[String]) -> BTreeSet<String> {
    let children = primary_children(stack);
    collapsed
        .iter()
        .flat_map(|branch| descendants(&children, branch.as_str()))
        .map(str::to_owned)
        .collect()
}

fn checkout_action(summary: Option<&StackBranchSummary>, index: usize) -> Option<StackAction> {
    summary.is_some_and(|summary| !summary.checked_out).then_some(StackAction::Checkout(index))
}

fn visible_order(stack: &Stack, collapsed: &[String]) -> Vec<usize> {
    let (nodes, edges, kept) = pruned(stack, &hidden_branches(stack, collapsed));
    stack_rails(&nodes, &edges).into_iter().map(|(index, _)| kept[index]).collect()
}

fn node_index(stack: &Stack, branch: &str) -> Option<usize> {
    stack.nodes.iter().position(|node| node.branch_name == branch)
}

fn walk_order(stack: &Stack) -> Vec<usize> {
    stack_rails(&stack.nodes, &stack.edges).into_iter().map(|(index, _)| index).collect()
}

fn tally(chips: impl Iterator<Item = StackChip>) -> Vec<StackChip> {
    let mut counts: Vec<(StackChip, usize)> = Vec::new();
    for chip in chips {
        match counts.iter_mut().find(|(seen, _)| *seen == chip) {
            Some((_, count)) => *count += 1,
            None => counts.push((chip, 1)),
        }
    }
    counts
        .into_iter()
        .map(|(chip, count)| StackChip {
            label: copy::stack_overview_count(count, &chip.label),
            tone: chip.tone,
        })
        .collect()
}

fn overview_groups(rows: &[StackTableRow]) -> Vec<StackOverviewGroup> {
    if rows.is_empty() {
        return Vec::new();
    }
    let group = |title, pick: fn(&StackTableRow) -> &StackChip| StackOverviewGroup {
        title,
        chips: tally(rows.iter().map(|row| pick(row).clone())),
    };
    vec![
        group(copy::STACK_COLUMN_PULL_REQUEST, |row| &row.pull_request),
        group(copy::STACK_COLUMN_CI, |row| &row.ci),
        group(copy::STACK_COLUMN_SYNC, |row| &row.sync),
    ]
}

fn root_label(stack: &Stack) -> String {
    match walk_order(stack).first() {
        Some(index) => stack.nodes[*index].branch_name.clone(),
        None => stack.trunk_branch.clone(),
    }
}

fn provenance_chip(stack: &Stack) -> StackChip {
    match &stack.provenance {
        StackProvenance::Native {} => chip(copy::STACK_PROVENANCE_NATIVE, BadgeTone::Accent),
        StackProvenance::Imported { .. } => chip(copy::STACK_PROVENANCE_IMPORTED, BadgeTone::Info),
        StackProvenance::DiscoveredFromProvider { provider } => {
            chip(copy::stack_provenance_discovered(provider.label()), BadgeTone::Info)
        }
    }
}

fn operation_tone(state: &StackOperationState) -> BadgeTone {
    match state {
        StackOperationState::Planned | StackOperationState::Running => BadgeTone::Info,
        StackOperationState::Paused { .. } => BadgeTone::Warning,
        StackOperationState::Completed => BadgeTone::Success,
        StackOperationState::Aborted => BadgeTone::Neutral,
        StackOperationState::Failed { .. } => BadgeTone::Danger,
    }
}

fn latest_operation<'a>(data: &'a StackPanelData, stack: &Stack) -> Option<&'a StackOperation> {
    data.operations.iter().rev().find(|operation| operation.stack_id == stack.id)
}

fn operation_status(operation: &StackOperation) -> StackChip {
    chip(operation_state_label(&operation.state), operation_tone(&operation.state))
}

fn merge_grids(check: &StackUpstreamMergeCheck) -> (StackGrid, StackGrid) {
    let detail = check.banner.as_ref().and_then(|banner| merge_detail(&banner.plan.detection));
    let matched = StackGrid {
        headers: copy::STACK_MERGE_MATCHED_COLUMNS,
        rows: detail
            .into_iter()
            .flat_map(|(_, matched, _)| matched)
            .map(|pair| {
                vec![short_oid(&pair.branch_commit_oid), short_oid(&pair.upstream_commit_oid)]
            })
            .collect(),
    };
    let unmatched = StackGrid {
        headers: copy::STACK_MERGE_UNMATCHED_COLUMNS,
        rows: detail
            .into_iter()
            .flat_map(|(_, _, unmatched)| unmatched)
            .map(|oid| vec![short_oid(oid)])
            .collect(),
    };
    (matched, unmatched)
}

pub fn stack_label(stack: &Stack) -> String {
    match &stack.display_name {
        Some(name) => name.clone(),
        None => root_label(stack),
    }
}

type MergeDetail<'a> = (StackMergeKind, &'a [StackMergePatchPairing], &'a [String]);

fn merge_detail(detection: &StackMergeDetection) -> Option<MergeDetail<'_>> {
    match detection {
        StackMergeDetection::NotMerged => None,
        StackMergeDetection::Merged { merge_kind, matched } => {
            Some((*merge_kind, matched.as_slice(), &[]))
        }
        StackMergeDetection::PartiallyMerged { merge_kind, matched, unmatched_branch_commits } => {
            Some((*merge_kind, matched.as_slice(), unmatched_branch_commits.as_slice()))
        }
    }
}

fn merge_kind_label(kind: StackMergeKind) -> &'static str {
    match kind {
        StackMergeKind::MergeCommit => copy::STACK_MERGE_KIND_COMMIT,
        StackMergeKind::Rebase => copy::STACK_MERGE_KIND_REBASE,
        StackMergeKind::Squash => copy::STACK_MERGE_KIND_SQUASH,
    }
}

fn upstream_entry(
    check: &StackUpstreamMergeCheck,
    stacks: &[Stack],
    reviewing: bool,
) -> StackEntry {
    let mut actions = Vec::new();
    let (label, detail) = match &check.banner {
        Some(banner) => {
            if stacks.iter().any(|stack| stack.id.as_str() == banner.plan.stack_id) {
                actions.push((StackAction::SelectUpstreamStack, copy::STACK_ACTION_OPEN));
            }
            actions.push((StackAction::ReparentUpstream, copy::STACK_ACTION_REPARENT));
            if merge_detail(&banner.plan.detection).is_some() {
                let label = match reviewing {
                    true => copy::STACK_UPSTREAM_HIDE,
                    false => copy::STACK_UPSTREAM_REVIEW,
                };
                actions.push((StackAction::ToggleUpstreamReview, label));
            }
            let detail = match merge_detail(&banner.plan.detection) {
                Some((kind, matched, unmatched)) => copy::stack_merge_summary(
                    merge_kind_label(kind),
                    matched.len(),
                    unmatched.len(),
                ),
                None => String::new(),
            };
            (
                copy::stack_upstream_merged(
                    &banner.plan.upstream_branch,
                    &banner.plan.edge.child_branch,
                    &banner.plan.edge.parent_branch,
                ),
                detail,
            )
        }
        None => {
            if check.incomplete {
                actions.push((StackAction::ContinueUpstreamScan, copy::STACK_ACTION_CONTINUE_SCAN));
            }
            (copy::STACK_UPSTREAM_NONE.to_owned(), String::new())
        }
    };
    actions.push((StackAction::DismissUpstream, copy::STACK_ACTION_DISMISS));
    StackEntry { label, detail, actions }
}

const PREVIEW_VERDICTS: [StackNodePreviewVerdict; 6] = [
    StackNodePreviewVerdict::Unchanged,
    StackNodePreviewVerdict::Clean,
    StackNodePreviewVerdict::AutoResolved,
    StackNodePreviewVerdict::NeedsResolution,
    StackNodePreviewVerdict::JoinTreeDiverged,
    StackNodePreviewVerdict::BlockedByUpstreamConflict,
];

fn conflicting(verdict: StackNodePreviewVerdict) -> bool {
    matches!(
        verdict,
        StackNodePreviewVerdict::NeedsResolution
            | StackNodePreviewVerdict::JoinTreeDiverged
            | StackNodePreviewVerdict::BlockedByUpstreamConflict
    )
}

fn verdict_tone(verdict: StackNodePreviewVerdict) -> BadgeTone {
    match verdict {
        StackNodePreviewVerdict::Unchanged => BadgeTone::Neutral,
        StackNodePreviewVerdict::Clean | StackNodePreviewVerdict::AutoResolved => {
            BadgeTone::Success
        }
        _ => BadgeTone::Warning,
    }
}

fn moved_oid(reference: &StackAffectedRef) -> Option<&str> {
    reference.proposed_oid.as_deref().filter(|proposed| *proposed != reference.current_oid)
}

fn affected_ref<'a>(preview: &'a StackPreview, branch: &str) -> Option<&'a StackAffectedRef> {
    let name = format!("{}{branch}", copy::GIT_LOCAL_BRANCH_PREFIX);
    preview.affected_refs.iter().find(|reference| reference.ref_name == name)
}

fn after_cell(reference: Option<&StackAffectedRef>, verdict: StackNodePreviewVerdict) -> String {
    match reference.and_then(moved_oid) {
        Some(oid) if matches!(verdict, StackNodePreviewVerdict::BlockedByUpstreamConflict) => {
            copy::stack_provisional_oid(&short_oid(oid))
        }
        Some(oid) => short_oid(oid),
        None => copy::STACK_PREVIEW_UNCHANGED.to_owned(),
    }
}

fn text_cell(value: Option<String>) -> String {
    match value {
        Some(text) => text,
        None => copy::STACK_VALUE_MISSING.to_owned(),
    }
}

fn collapse_badge(verdict: StackSyntheticAnchorVerdict) -> &'static str {
    match verdict {
        StackSyntheticAnchorVerdict::Recovered | StackSyntheticAnchorVerdict::Unrecorded => {
            copy::STACK_COLLAPSE_BADGE
        }
        _ => copy::STACK_ANCHOR_DECLINED_BADGE,
    }
}

fn preview_scope(preview: &StackPreview, stack: &Stack) -> BTreeSet<String> {
    let Some(root) = &preview.root_branch else {
        return stack.nodes.iter().map(|node| node.branch_name.clone()).collect();
    };
    let mut scope = BTreeSet::from([root.clone()]);
    let mut pending = vec![root.as_str()];
    while let Some(parent) = pending.pop() {
        for edge in stack.edges.iter().filter(|edge| edge.primary && edge.parent_branch == parent) {
            if scope.insert(edge.child_branch.clone()) {
                pending.push(edge.child_branch.as_str());
            }
        }
    }
    scope
}

fn scoped_preview(preview: &StackPreview, stack: &Stack) -> StackPreview {
    let scope = preview_scope(preview, stack);
    StackPreview {
        nodes: preview
            .nodes
            .iter()
            .filter(|node| scope.contains(&node.branch_name))
            .cloned()
            .collect(),
        affected_refs: preview
            .affected_refs
            .iter()
            .filter(|reference| {
                reference
                    .ref_name
                    .strip_prefix(copy::GIT_LOCAL_BRANCH_PREFIX)
                    .is_some_and(|branch| scope.contains(branch))
            })
            .cloned()
            .collect(),
        before_edges: preview
            .before_edges
            .iter()
            .filter(|edge| scope.contains(&edge.child_branch))
            .cloned()
            .collect(),
        after_edges: preview
            .after_edges
            .iter()
            .filter(|edge| scope.contains(&edge.child_branch))
            .cloned()
            .collect(),
        root_branch: preview.root_branch.clone(),
        stack_id: preview.stack_id.clone(),
        operation_kind: preview.operation_kind,
    }
}

fn preview_grid(preview: &StackPreview, stack: &Stack) -> StackGrid {
    let rows = preview
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let reference = affected_ref(preview, &node.branch_name);
            let parent = stack
                .edges
                .iter()
                .find(|edge| edge.primary && edge.child_branch == node.branch_name)
                .map(|edge| edge.parent_branch.clone());
            let tip = stack
                .nodes
                .iter()
                .find(|member| member.branch_name == node.branch_name)
                .map(|member| member.tip_oid.as_str());
            let before = reference.map(|found| found.current_oid.as_str()).or(tip).map(short_oid);
            let verdict = verdict_label(node.verdict);
            let state = match &node.merge_base_collapse {
                Some(collapse) => {
                    copy::stack_collapse_state(verdict, collapse_badge(collapse.anchor_verdict))
                }
                None => verdict.to_owned(),
            };
            vec![
                (index + 1).to_string(),
                node.branch_name.clone(),
                text_cell(parent),
                text_cell(before),
                after_cell(reference, node.verdict),
                state,
            ]
        })
        .collect();
    StackGrid { headers: copy::STACK_PREVIEW_COLUMNS, rows }
}

fn preview_collapses(preview: &StackPreview) -> Vec<String> {
    preview
        .nodes
        .iter()
        .filter_map(|node| {
            node.merge_base_collapse.as_ref().map(|collapse| {
                let recovered = collapse.recovered_anchor_oid.as_deref().map(short_oid);
                copy::stack_collapse_line(
                    &node.branch_name,
                    collapse_badge(collapse.anchor_verdict),
                    &copy::stack_collapse_explainer(
                        collapse.anchor_verdict,
                        &short_oid(&collapse.graph_merge_base_oid),
                        recovered.as_deref(),
                    ),
                )
            })
        })
        .collect()
}

fn graph_depth(
    parents: &BTreeMap<&str, Vec<&str>>,
    branch: &str,
    trail: &mut Vec<String>,
) -> usize {
    if trail.iter().any(|seen| seen == branch) {
        return 0;
    }
    trail.push(branch.to_owned());
    let depth = parents
        .get(branch)
        .into_iter()
        .flatten()
        .fold(0, |deepest, parent| deepest.max(graph_depth(parents, parent, trail) + 1));
    trail.pop();
    depth
}

fn preview_graph(
    heading: &'static str,
    edges: &[StackPreviewEdge],
    nodes: &[StackNodePreview],
) -> StackPreviewGraph {
    let names: BTreeSet<&str> = edges
        .iter()
        .flat_map(|edge| [edge.child_branch.as_str(), edge.parent_branch.as_str()])
        .chain(nodes.iter().map(|node| node.branch_name.as_str()))
        .collect();
    let mut parents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in edges {
        parents.entry(edge.child_branch.as_str()).or_default().push(edge.parent_branch.as_str());
    }
    let mut rows: Vec<(&str, StackGraphRow)> = names
        .iter()
        .map(|name| {
            let incoming: Vec<&StackPreviewEdge> =
                edges.iter().filter(|edge| edge.child_branch == *name).collect();
            let unresolved = match incoming.is_empty() {
                true => !edges.iter().any(|edge| edge.parent_branch == *name),
                false => incoming.iter().all(|edge| edge.child_oid.is_none()),
            };
            let joins: Vec<&str> = incoming
                .iter()
                .filter(|edge| !edge.primary)
                .map(|edge| edge.parent_branch.as_str())
                .collect();
            let verdict = match nodes.iter().find(|node| node.branch_name == *name) {
                Some(node) => node.verdict,
                None => StackNodePreviewVerdict::Unchanged,
            };
            let row = StackGraphRow {
                depth: graph_depth(&parents, name, &mut Vec::new()),
                label: copy::stack_graph_label(name, unresolved, &joins),
                tone: verdict_tone(verdict),
            };
            (*name, row)
        })
        .collect();
    let order = grouped_order(&names, &parents);
    rows.sort_by_key(|(name, _)| order.iter().position(|ordered| ordered == name));
    StackPreviewGraph { heading, rows: rows.into_iter().map(|(_, row)| row).collect() }
}

fn grouped_order<'a>(
    names: &BTreeSet<&'a str>,
    parents: &BTreeMap<&'a str, Vec<&'a str>>,
) -> Vec<&'a str> {
    let mut children: BTreeMap<&str, Vec<&'a str>> = BTreeMap::new();
    for name in names {
        for parent in parents.get(name).into_iter().flatten() {
            children.entry(*parent).or_default().push(*name);
        }
    }
    let (roots, rest): (Vec<&'a str>, Vec<&'a str>) =
        names.iter().copied().partition(|name| !parents.contains_key(name));
    let mut pending: Vec<&'a str> = roots.into_iter().chain(rest).rev().collect();
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    while let Some(name) = pending.pop() {
        if seen.insert(name) {
            order.push(name);
            pending.extend(children.get(name).into_iter().flatten().rev().copied());
        }
    }
    order
}

fn preview_graphs(preview: &StackPreview) -> Vec<StackPreviewGraph> {
    if preview.before_edges.is_empty() && preview.after_edges.is_empty() {
        return Vec::new();
    }
    vec![
        preview_graph(copy::STACK_GRAPH_BEFORE, &preview.before_edges, &preview.nodes),
        preview_graph(copy::STACK_GRAPH_AFTER, &preview.after_edges, &preview.nodes),
    ]
}

fn preview_summary(preview: &StackPreview) -> Vec<StackChip> {
    let moving = preview.affected_refs.iter().filter(|reference| moved_oid(reference).is_some());
    let mut chips = vec![chip(copy::stack_preview_moving(moving.count()), BadgeTone::Neutral)];
    chips.extend(PREVIEW_VERDICTS.iter().filter_map(|verdict| {
        let count = preview.nodes.iter().filter(|node| node.verdict == *verdict).count();
        (count > 0).then(|| {
            chip(
                copy::stack_preview_verdict(verdict_label(*verdict), count),
                verdict_tone(*verdict),
            )
        })
    }));
    if preview.nodes.iter().any(|node| conflicting(node.verdict)) {
        chips.push(chip(copy::STACK_PREVIEW_CONFLICTS, BadgeTone::Warning));
    }
    if preview.nodes.is_empty() {
        chips.push(chip(copy::STACK_PREVIEW_NOTHING, BadgeTone::Neutral));
    }
    chips
}

fn settled_move(preview: &StackPreview, branch: &str) -> bool {
    preview.nodes.iter().any(|node| {
        node.branch_name == branch
            && !matches!(node.verdict, StackNodePreviewVerdict::BlockedByUpstreamConflict)
    }) && affected_ref(preview, branch).and_then(moved_oid).is_some()
}

fn next_steps(preview: &StackPreview, stack: &Stack) -> Vec<String> {
    let bound = |branch: &str| {
        stack
            .nodes
            .iter()
            .find(|node| node.branch_name == branch)
            .and_then(|node| node.provider_binding.as_ref())
    };
    let pushes = preview
        .nodes
        .iter()
        .filter(|node| {
            settled_move(preview, &node.branch_name) && bound(&node.branch_name).is_some()
        })
        .map(|node| copy::stack_push_step(&node.branch_name));
    let retargets = preview
        .after_edges
        .iter()
        .filter(|edge| edge.primary && settled_move(preview, &edge.child_branch))
        .filter_map(|edge| {
            bound(&edge.child_branch)
                .filter(|binding| binding.target_branch != edge.parent_branch)
                .map(|_| copy::stack_retarget_step(&edge.child_branch, &edge.parent_branch))
        });
    pushes.chain(retargets).collect()
}

fn remote_tip_cell(tip: Option<&StackSubmissionRemoteTip>) -> String {
    match tip {
        Some(StackSubmissionRemoteTip::AtOid { oid }) => short_oid(oid),
        Some(StackSubmissionRemoteTip::Absent) => copy::STACK_REMOTE_ABSENT.to_owned(),
        None => copy::STACK_REMOTE_UNAVAILABLE.to_owned(),
    }
}

fn submission_in_scope(submission: &StackSubmissionPreview, branch: &str) -> bool {
    submission.root_branch.is_none()
        || submission.layers_bottom_to_top.iter().any(|layer| layer.branch_name == branch)
}

fn scoped_chains(
    submission: &StackSubmissionPreview,
    chains: &[StackProjectedChain],
) -> Vec<Vec<String>> {
    chains
        .iter()
        .map(|chain| {
            chain
                .bottom_to_top_branches
                .iter()
                .filter(|branch| submission_in_scope(submission, branch))
                .cloned()
                .collect::<Vec<_>>()
        })
        .filter(|chain| !chain.is_empty())
        .collect()
}

fn submission_projection(submission: &StackSubmissionPreview) -> Vec<String> {
    let projection = &submission.provider_projection;
    let line =
        |label: &'static str| move |chain: Vec<String>| copy::stack_chain_line(label, &chain);
    scoped_chains(submission, &projection.native_chains)
        .into_iter()
        .map(line(copy::STACK_PROJECTION_NATIVE))
        .chain(
            scoped_chains(submission, &projection.base_chains)
                .into_iter()
                .map(line(copy::STACK_PROJECTION_BASE)),
        )
        .collect()
}

fn submission_actions(submission: &StackSubmissionPreview) -> Vec<String> {
    submission
        .planned_actions
        .iter()
        .filter(|action| match action {
            StackSubmissionAction::LeasePush { .. } => false,
            StackSubmissionAction::CreateNativeStack { projected_chain, .. } => {
                let branches = &projected_chain.bottom_to_top_branches;
                !branches.is_empty()
                    && branches.iter().all(|branch| submission_in_scope(submission, branch))
            }
            StackSubmissionAction::CreateChangeRequest { branch_name, .. }
            | StackSubmissionAction::RetargetBase { branch_name, .. }
            | StackSubmissionAction::UnstackPullRequest { branch_name, .. }
            | StackSubmissionAction::AddToNativeStack { branch_name, .. } => {
                submission_in_scope(submission, branch_name)
            }
        })
        .map(copy::stack_submission_action)
        .collect()
}

fn submission_grid(submission: &StackSubmissionPreview) -> StackGrid {
    let rows = submission
        .layers_bottom_to_top
        .iter()
        .enumerate()
        .map(|(index, layer)| {
            let observed = submission
                .observed_remote_tips
                .iter()
                .find(|observed| observed.branch_name == layer.branch_name)
                .map(|observed| &observed.tip);
            let fence = submission
                .planned_actions
                .iter()
                .find_map(|action| match action {
                    StackSubmissionAction::LeasePush { layer: pushed, lease_fence }
                        if pushed.branch_name == layer.branch_name =>
                    {
                        Some(lease_fence)
                    }
                    _ => None,
                })
                .or(observed);
            let base = submission
                .provider_projection
                .change_request_bases
                .iter()
                .find(|base| base.branch_name == layer.branch_name)
                .map(|base| base.target_branch.clone());
            vec![
                (index + 1).to_string(),
                layer.branch_name.clone(),
                short_oid(&layer.tip_oid),
                remote_tip_cell(fence),
                remote_tip_cell(observed),
                text_cell(base),
            ]
        })
        .collect();
    StackGrid { headers: copy::STACK_SUBMISSION_COLUMNS, rows }
}

pub(super) fn paused_pauses(operation: &StackOperation) -> &[StackPause] {
    match &operation.state {
        StackOperationState::Paused { pauses } => pauses,
        _ => &[],
    }
}

fn pause_worktree(pause: &StackPause) -> Result<PathBuf, StackRefusal> {
    let path = PathBuf::from(&pause.worktree_path);
    path.is_absolute().then_some(path).ok_or(StackRefusal::NoWorktree)
}

fn paused_branch(operation: &StackOperation, choice: Option<&(String, String)>) -> Option<String> {
    selected_pause(operation, choice).map(|pause| pause.branch_name.clone())
}

fn all_operations(data: &StackPanelData) -> impl Iterator<Item = &StackOperation> {
    data.operations.iter().chain(&data.recoverable_operations)
}

fn awaiting_clean_up(operation: &StackOperation) -> bool {
    operation.kind == StackOperationKind::Restack && operation.state == StackOperationState::Aborted
}

fn toggle_member(list: &mut Vec<String>, value: String) {
    match list.iter().position(|member| *member == value) {
        Some(position) => {
            list.remove(position);
        }
        None => list.push(value),
    }
}

impl StackModel {
    pub fn close(&mut self) {
        self.expanded.clear();
        self.expanded_restores.clear();
        self.all_restores = false;
        self.all_candidates = false;
        self.preview = None;
        self.pending = None;
        self.imports_detected = false;
        self.import_review = None;
        self.pause_choice = None;
        self.gate.begin();
    }

    pub fn begin_load(&mut self) -> u64 {
        self.gate.begin()
    }

    pub fn mark_restores_unloaded(&mut self) {
        self.restores_loaded = false;
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn set_data(&mut self, data: StackPanelData, now: i64) {
        self.refreshed_at = Some(now);
        let selected_id = data.selected.as_ref().map(|stack| stack.id.as_str().to_owned());
        let selected = selected_id.as_deref();
        let other_stack = |id: &StackId| selected != Some(id.as_str());
        if self.preview.as_ref().is_some_and(|preview| other_stack(&preview.stack_id))
            || self.submission.as_ref().is_some_and(|preview| other_stack(&preview.stack_id))
        {
            self.clear_restack_preview();
        }
        self.trim_disclosures(&data);
        if data.operations.is_empty() && data.recoverable_operations.is_empty() {
            self.show_recoveries = false;
        }
        self.data = Some(data);
        self.restores_loaded = true;
        let stale = matches!(
            &self.renaming,
            Some(id) if selected_id.as_deref() != Some(id.as_str())
        );
        if stale {
            self.close_form();
        }
    }

    fn trim_disclosures(&mut self, data: &StackPanelData) {
        let branches: BTreeSet<&str> = data
            .selected
            .iter()
            .flat_map(|stack| stack.nodes.iter().map(|node| node.branch_name.as_str()))
            .collect();
        self.collapsed.retain(|branch| branches.contains(branch.as_str()));
        self.focus = self.focus.take().filter(|focus| branches.contains(focus.as_str()));
        let operations: BTreeSet<&str> =
            all_operations(data).map(|operation| operation.id.as_str()).collect();
        self.expanded_operations.retain(|id| operations.contains(id.as_str()));
        let restores: BTreeSet<&str> =
            data.restore_points.iter().map(|point| point.operation_id.as_str()).collect();
        self.expanded_restores.retain(|id| restores.contains(id.as_str()));
    }

    pub fn unannounced_empty_trunk(&mut self, is_local: impl Fn(&str) -> bool) -> bool {
        let Some(selected) = self.data.as_ref().and_then(|data| data.selected.as_ref()) else {
            return false;
        };
        let key = copy::stack_trunk_key(selected.id.as_str(), &selected.trunk_branch);
        let missing = selected.nodes.is_empty() && !is_local(selected.trunk_branch.as_str());
        let unannounced = !self.warned_trunks.contains(&key);
        if missing && unannounced {
            self.warned_trunks.push(key);
        }
        missing && unannounced
    }

    pub fn unannounced_unsupported(&mut self, details: Vec<String>) -> Vec<String> {
        let unannounced: Vec<String> = details
            .into_iter()
            .filter(|detail| !self.warned_unsupported.contains(detail))
            .collect();
        self.warned_unsupported.extend(unannounced.iter().cloned());
        unannounced
    }

    pub fn select_pause(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause = paused_pauses(operation).get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pause_choice = Some((operation.id.as_str().to_owned(), pause.branch_name.clone()));
        Ok(())
    }

    pub fn resolver_path(&self) -> Result<PathBuf, StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause =
            selected_pause(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        pause_worktree(pause)
    }

    pub fn conflict_agent_target(&self) -> Result<(String, String), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause =
            selected_pause(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        Ok((operation.id.as_str().to_owned(), pause.branch_name.clone()))
    }

    pub fn conflict_agent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let (operation_id, branch_name) = self.conflict_agent_target()?;
        Ok(StackPlan::ConflictAgent { operation_id, branch_name })
    }

    fn proposed_run(&self) -> Result<(String, String, AgentRunId), StackRefusal> {
        let (operation_id, branch_name) = self.conflict_agent_target()?;
        self.agent_track
            .as_ref()
            .filter(|track| {
                track.proposal.is_some()
                    && track.operation_id == operation_id
                    && track.branch_name == branch_name
            })
            .map(|track| (operation_id, branch_name, track.run_id))
            .ok_or(StackRefusal::NoAgentProposal)
    }

    pub fn accept_agent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let (operation_id, branch_name, run_id) = self.proposed_run()?;
        Ok(StackPlan::AcceptConflictAgent { operation_id, branch_name, run_id })
    }

    pub fn reject_agent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let (operation_id, branch_name, run_id) = self.proposed_run()?;
        Ok(StackPlan::RejectConflictAgent { operation_id, branch_name, run_id })
    }

    pub fn set_conflict_agent(
        &mut self,
        lane: Option<ConflictAgentLane>,
        draft: Option<ConflictAgentDraft>,
    ) -> Option<AgentRunId> {
        self.agent_lane = match lane {
            Some(_) => AgentLane::Offered,
            None => AgentLane::Withheld,
        };
        let (operation_id, branch_name) = self.conflict_agent_target().ok()?;
        let draft = draft?;
        if self.agent_track.as_ref().is_some_and(|track| track.run_id == draft.run_id) {
            return None;
        }
        let pending = draft.proposal.is_none();
        self.agent_track = Some(AgentTrack {
            operation_id,
            branch_name,
            run_id: draft.run_id,
            proposal: draft.proposal,
        });
        pending.then_some(draft.run_id)
    }

    pub fn track_agent_run(&mut self, run_id: AgentRunId) -> Result<(), StackRefusal> {
        let (operation_id, branch_name) = self.conflict_agent_target()?;
        self.agent_track = Some(AgentTrack { operation_id, branch_name, run_id, proposal: None });
        Ok(())
    }

    pub fn set_agent_proposal(&mut self, run_id: AgentRunId, proposal: ConflictAgentProposal) {
        if let Some(track) = self.agent_track.as_mut().filter(|track| track.run_id == run_id) {
            track.proposal = Some(proposal);
        }
    }

    pub fn forget_agent_run(&mut self) {
        self.agent_track = None;
    }

    pub fn pending_agent_probe(&self) -> Option<(String, String)> {
        self.conflict_agent_target().ok()
    }

    pub fn resolve_branch(&mut self, index: usize) -> Result<PathBuf, StackRefusal> {
        let branch = self.node(index)?.branch_name.clone();
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause = paused_pauses(operation)
            .iter()
            .find(|pause| pause.branch_name == branch)
            .ok_or(StackRefusal::NoPause)?;
        let path = pause_worktree(pause)?;
        let operation_id = operation.id.as_str().to_owned();
        self.pause_choice = Some((operation_id, branch));
        Ok(path)
    }

    pub fn take_failures(&mut self) -> Vec<String> {
        let Some(data) = &self.data else {
            return Vec::new();
        };
        if matches!(
            data.listing.discovery_state,
            shared_types::StackDiscoveryState::RepositoryUnavailable
        ) {
            return Vec::new();
        }
        let failed: Vec<(&str, &String)> = all_operations(data)
            .filter_map(|operation| match &operation.state {
                StackOperationState::Failed { detail } => Some((operation.id.as_str(), detail)),
                _ => None,
            })
            .collect();
        self.reported_failures.retain(|reported| failed.iter().any(|(id, _)| id == reported));
        let mut lines = Vec::new();
        for (id, detail) in failed {
            if !self.reported_failures.iter().any(|reported| reported == id) {
                self.reported_failures.push(id.to_owned());
                lines.push(detail.clone());
            }
        }
        lines
    }

    fn latest_paused<'a>(&self, data: &'a StackPanelData) -> Option<&'a StackOperation> {
        let stack = data.selected.as_ref()?;
        data.operations.iter().rev().find(|operation| {
            operation.stack_id == stack.id && !paused_pauses(operation).is_empty()
        })
    }

    fn reparent_offered(&self, branch: &str) -> bool {
        self.upstream
            .as_ref()
            .and_then(|check| check.banner.as_ref())
            .is_some_and(|banner| banner.plan.edge.child_branch == branch)
    }

    pub fn set_imports(&mut self, imports: Vec<StackImportOffer>) {
        self.imports = imports;
        self.imports_detected = true;
        self.import_review = None;
    }

    fn visible_imports(&self) -> impl Iterator<Item = (usize, &StackImportOffer)> {
        self.imports.iter().enumerate().filter(|(_, offer)| !self.already_imported(offer))
    }

    fn already_imported(&self, offer: &StackImportOffer) -> bool {
        let snapshot = &offer.preview.snapshot;
        self.data.iter().flat_map(|data| data.listing.stacks.iter()).any(|stack| {
            matches!(
                &stack.provenance,
                StackProvenance::Imported { record }
                    if record.snapshot.tool == snapshot.tool
                        && record.snapshot.location == snapshot.location
                        && record.snapshot.digest == snapshot.digest
            )
        })
    }

    pub fn attention(&self) -> Vec<StackEntry> {
        let Some(data) = &self.data else {
            return Vec::new();
        };
        let upstream = self
            .upstream
            .as_ref()
            .map(|check| upstream_entry(check, &data.listing.stacks, self.upstream_review));
        let count = data.operations.len() + data.recoverable_operations.len();
        let recovery = (count > 0).then(|| StackEntry {
            label: copy::stack_recovery_count(count),
            detail: String::new(),
            actions: vec![(
                StackAction::ToggleRecoveries,
                if self.show_recoveries {
                    copy::STACK_RECOVERY_HIDE
                } else {
                    copy::STACK_RECOVERY_REVIEW
                },
            )],
        });
        upstream.into_iter().chain(recovery).collect()
    }

    fn import_review_entries(&self) -> Vec<StackEntry> {
        let Some((index, offer)) = self
            .import_review
            .and_then(|index| self.imports.get(index).map(|offer| (index, offer)))
        else {
            return Vec::new();
        };
        let preview = &offer.preview;
        let count = note_entry(
            copy::stack_import_stacks(preview.stacks.len()),
            copy::STACK_IMPORT_HANDOFF_BANNER.to_owned(),
        );
        let note = (!preview.membership_choices.is_empty()).then(|| {
            note_entry(
                copy::stack_import_membership_note(distinct_branches(&preview.membership_choices)),
                String::new(),
            )
        });
        let choices = preview
            .membership_choices
            .iter()
            .enumerate()
            .map(|(position, choice)| membership_entry(position, choice));
        let frozen = (!preview.frozen_branches.is_empty()).then(|| {
            note_entry(
                copy::stack_import_frozen(preview.frozen_branches.len()),
                preview.frozen_branches.join(copy::STACK_BRANCH_SEPARATOR),
            )
        });
        let mut seen: Vec<(&str, u64)> = Vec::new();
        let hints = preview.binding_hints.iter().filter_map(|hint| {
            let key = (hint.branch_name.as_str(), hint.change_request_number);
            (!seen.contains(&key)).then(|| {
                seen.push(key);
                note_entry(copy::stack_import_binding(key.0, key.1), String::new())
            })
        });
        let submit = import_summary_entry(
            offer,
            vec![
                (StackAction::Import(index), copy::STACK_ACTION_IMPORT),
                (StackAction::CloseImportReview, copy::STACK_ACTION_DISMISS_IMPORT),
            ],
        );
        std::iter::once(count)
            .chain(note)
            .chain(choices)
            .chain(frozen)
            .chain(hints)
            .chain([submit])
            .collect()
    }

    fn empty_state(&self, data: &StackPanelData) -> StackEmpty {
        let candidates = !data.listing.candidates.is_empty() || !data.remote.stacks.is_empty();
        let importable = self.visible_imports().any(|(_, offer)| !offer.preview.stacks.is_empty());
        StackEmpty {
            title: match candidates {
                true => copy::STACK_EMPTY_TITLE,
                false => copy::STACK_EMPTY_HEADING,
            },
            detail: match (candidates, importable) {
                (true, _) => copy::STACK_EMPTY_CANDIDATES_REASON,
                (false, true) => copy::STACK_EMPTY_IMPORTABLE_REASON,
                (false, false) => copy::STACK_EMPTY_REASON,
            },
            can_import: importable,
        }
    }

    pub fn review_import(&mut self, index: usize) -> Result<(), StackRefusal> {
        self.imports.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.import_review = Some(index);
        Ok(())
    }

    pub fn open_import(&mut self) -> Result<(), StackRefusal> {
        let index = self
            .visible_imports()
            .find(|(_, offer)| !offer.preview.stacks.is_empty())
            .map(|(index, _)| index)
            .ok_or(StackRefusal::NoImportable)?;
        self.review_import(index)
    }

    pub fn close_import_review(&mut self) {
        self.import_review = None;
    }

    pub fn toggle_membership(&mut self, position: usize) -> Result<(), StackRefusal> {
        let index = self.import_review.ok_or(StackRefusal::UnknownRow)?;
        let choice = self
            .imports
            .get_mut(index)
            .and_then(|offer| offer.preview.membership_choices.get_mut(position))
            .ok_or(StackRefusal::UnknownRow)?;
        choice.keep = match choice.keep {
            StackMembershipKeep::Existing => StackMembershipKeep::Imported,
            StackMembershipKeep::Imported => StackMembershipKeep::Existing,
        };
        Ok(())
    }

    pub fn imports_detected(&self) -> bool {
        self.imports_detected
    }

    pub fn forget_imports(&mut self) {
        self.imports_detected = false;
        self.import_review = None;
    }

    pub fn selected_id(&self) -> Option<String> {
        let selected = self.data.as_ref()?.selected.as_ref()?;
        Some(selected.id.as_str().to_owned())
    }

    pub fn name_draft(&self) -> &str {
        &self.name_draft
    }

    pub fn set_name_draft(&mut self, draft: String) {
        self.name_draft = draft;
    }

    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    pub fn form_subject(&self) -> Option<String> {
        let id = self.renaming.as_ref()?;
        let stack = self.data.as_ref()?.listing.stacks.iter().find(|stack| stack.id == *id)?;
        Some(stack_label(stack))
    }

    pub fn owned_branches(&self) -> BTreeSet<&str> {
        self.data.iter().flat_map(|data| owned_branches(&data.listing.stacks)).collect()
    }

    pub fn open_rename(&mut self) -> Result<(), StackRefusal> {
        let stack = self.selected()?;
        let id = stack.id.clone();
        self.name_draft = stack.display_name.iter().cloned().collect();
        self.renaming = Some(id);
        Ok(())
    }

    pub fn close_form(&mut self) {
        self.name_draft.clear();
        self.renaming = None;
    }

    pub fn set_preview(&mut self, preview: StackPreview) {
        self.preview = Some(preview);
    }

    pub fn clear_preview(&mut self) {
        self.clear_restack_preview();
        self.upstream = None;
    }

    pub fn clear_restack_preview(&mut self) {
        self.preview = None;
        self.submission = None;
    }

    pub fn set_submission(&mut self, preview: StackSubmissionPreview) {
        self.submission = Some(preview);
    }

    pub fn set_upstream(&mut self, check: StackUpstreamMergeCheck) {
        self.upstream = Some(check);
        self.upstream_review = false;
        self.upstream_scan_rounds = self.pending_scan_rounds;
    }

    pub fn dismiss_upstream(&mut self) {
        self.upstream = None;
        self.upstream_review = false;
    }

    pub fn toggle_upstream_review(&mut self) {
        self.upstream_review = !self.upstream_review;
    }

    pub fn mode(&self) -> StackMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: StackMode) {
        self.mode = mode;
    }

    fn focused_index(&self, stack: &Stack) -> Option<usize> {
        let order = walk_order(stack);
        match &self.focus {
            Some(name) => order.into_iter().find(|index| stack.nodes[*index].branch_name == *name),
            None => order.first().copied(),
        }
    }

    pub fn focus_branch(&mut self, index: usize) -> Result<(), StackRefusal> {
        let name =
            self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)?.branch_name.clone();
        self.reveal(name)
    }

    pub fn key_action(&self, key: SidebarKey) -> Option<StackAction> {
        let stack = self.selected().ok()?;
        let order = visible_order(stack, &self.collapsed);
        let current = self.focused_index(stack);
        let position = current.and_then(|index| order.iter().position(|row| *row == index));
        let branch = |index: usize| stack.nodes[index].branch_name.as_str();
        let folded = |index: usize| self.collapsed.iter().any(|lane| lane == branch(index));
        match (key, current?) {
            (SidebarKey::Move(movement), _) => {
                let target = cursor_target(movement, position, order.len())?;
                order.get(target).map(|index| StackAction::SelectBranch(*index))
            }
            (SidebarKey::Open, index) => {
                let summary = self
                    .data
                    .as_ref()?
                    .summaries
                    .iter()
                    .find(|row| row.branch_name == branch(index));
                checkout_action(summary, index)
            }
            (SidebarKey::Expand, index) if folded(index) => Some(StackAction::ToggleLane(index)),
            (SidebarKey::Expand, index) => {
                let children = primary_children(stack).remove(branch(index))?;
                let first = order.iter().find(|row| children.contains(&branch(**row)))?;
                Some(StackAction::SelectBranch(*first))
            }
            (SidebarKey::Collapse, index)
                if child_count(stack, branch(index)) > 0 && !folded(index) =>
            {
                Some(StackAction::ToggleLane(index))
            }
            (SidebarKey::Collapse, index) => {
                let parent = primary_parent(stack, branch(index))?;
                node_index(stack, &parent.parent_branch).map(StackAction::SelectBranch)
            }
        }
    }

    pub fn step_focus(&mut self, forward: bool) -> Result<(), StackRefusal> {
        let stack = self.selected()?;
        let order = walk_order(stack);
        let current = self.focused_index(stack).ok_or(StackRefusal::UnknownRow)?;
        let position =
            order.iter().position(|index| *index == current).ok_or(StackRefusal::UnknownRow)?;
        let target = if forward { position.checked_add(1) } else { position.checked_sub(1) };
        let index = target.and_then(|target| order.get(target)).ok_or(StackRefusal::UnknownRow)?;
        let name = stack.nodes[*index].branch_name.clone();
        self.reveal(name)
    }

    fn reveal(&mut self, name: String) -> Result<(), StackRefusal> {
        let children = primary_children(self.selected()?);
        let covering: Vec<String> = self
            .collapsed
            .iter()
            .filter(|lane| descendants(&children, lane.as_str()).contains(name.as_str()))
            .cloned()
            .collect();
        self.collapsed.retain(|lane| !covering.contains(lane));
        self.focus = Some(name);
        Ok(())
    }

    pub fn body(&self, now: i64, pull_requests: &[PullRequestRowView]) -> StackBody {
        let Some(data) = &self.data else {
            return StackBody::Idle;
        };
        if matches!(
            data.listing.discovery_state,
            shared_types::StackDiscoveryState::RepositoryUnavailable
        ) {
            return StackBody::Unavailable(RepositoryUnavailableReason::Missing);
        }
        let paused = self.latest_paused(data);
        let selected = paused.and_then(|operation| {
            selected_pause(operation, self.pause_choice.as_ref()).map(|pause| (operation, pause))
        });
        let mut sections = StackSections {
            stacks: self.stack_entries(data, pull_requests),
            operations: all_operations(data)
                .enumerate()
                .filter(|(_, operation)| !awaiting_clean_up(operation))
                .map(|(index, operation)| {
                    let expanded =
                        self.expanded_operations.iter().any(|id| id == operation.id.as_str()).then(
                            || {
                                data.restore_points
                                    .iter()
                                    .find(|point| point.operation_id == operation.id)
                                    .map(|point| restore_label(data, point))
                            },
                        );
                    operation_entry(index, operation, expanded)
                })
                .collect(),
            pauses: paused
                .into_iter()
                .flat_map(|operation| pause_entries(operation, self.pause_choice.as_ref()))
                .collect(),
            pause_detail: selected
                .into_iter()
                .flat_map(|(operation, pause)| {
                    let track = self.agent_track.as_ref().filter(|track| {
                        track.operation_id == operation.id.as_str()
                            && track.branch_name == pause.branch_name
                    });
                    pause_detail(operation, pause, self.reparent_offered(&pause.branch_name))
                        .into_iter()
                        .chain(agent_entries(self.agent_lane, track))
                })
                .collect(),
            steps: data.latest_operation.iter().flat_map(step_entries).collect(),
            clean_up: all_operations(data)
                .enumerate()
                .filter(|(_, operation)| awaiting_clean_up(operation))
                .map(|(index, operation)| StackEntry {
                    label: operation_kind_label(operation.kind).to_owned(),
                    detail: operation_state_label(&operation.state).to_owned(),
                    actions: vec![(StackAction::Abort(index), copy::STACK_ACTION_CLEAN_UP)],
                })
                .collect(),
            candidates: data
                .listing
                .candidates
                .iter()
                .enumerate()
                .map(|(index, candidate)| candidate_row(index, candidate))
                .chain(
                    data.remote
                        .stacks
                        .iter()
                        .enumerate()
                        .map(|(index, stack)| remote_candidate_row(index, stack)),
                )
                .take(if self.all_candidates { usize::MAX } else { CANDIDATE_VISIBLE_LIMIT })
                .collect(),
            candidate_overflow: self.candidate_overflow(data),
            rejected: data
                .listing
                .rejected
                .iter()
                .map(|rejection| StackEntry {
                    label: rejection.branch_names.join(copy::STACK_BRANCH_SEPARATOR),
                    detail: rejection.reason.clone(),
                    actions: Vec::new(),
                })
                .collect(),
            empty: self.empty_state(data),
            import_review: self.import_review_entries(),
            restore_points: newest_restores(data)
                .into_iter()
                .take(self.visible_restores(data))
                .enumerate()
                .map(|(rank, (index, point))| {
                    let expanded =
                        self.expanded_restores.iter().any(|id| id == point.operation_id.as_str());
                    restore_entry(index, data, point, now, expanded, rank == 0)
                })
                .collect(),
            restore_overflow: self.restore_overflow(data),
            restores_loaded: self.restores_loaded,
            attention: self.attention(),
            recoveries: if self.show_recoveries { recovery_entries(data) } else { Vec::new() },
            show_recoveries: self.show_recoveries,
            ..StackSections::default()
        };
        if let Some(selected) = &data.selected {
            sections.mode = self.mode;
            sections.menu_open = self.menu_open;
            sections.out_of_sync = out_of_sync(data);
            sections.title = Some(self.title(selected, now));
            sections.table = self.table_rows(data, selected, &self.collapsed, pull_requests);
            sections.overview =
                overview_groups(&self.table_rows(data, selected, &[], pull_requests));
            sections.inspector = self.inspector(data, selected);
            sections.branches = self.branch_entries(data, selected);
            sections.can_preview = !selected.nodes.is_empty();
            sections.can_apply = self.preview.is_some();
            sections.can_submit = self.submission.is_some();
            if let (true, Some(check)) = (self.upstream_review, &self.upstream) {
                (sections.upstream_matched, sections.upstream_unmatched) = merge_grids(check);
            }
            sections.trunk = Some(StackTrunkRow {
                branch: selected.trunk_branch.clone(),
                rail: RowRail { style: RailStyle::Committed, node_lane: 0, segments: Vec::new() },
            });
        }
        if let (Some(preview), Some(stack)) = (&self.preview, &data.selected) {
            let scoped = scoped_preview(preview, stack);
            sections.preview = preview_grid(&scoped, stack);
            sections.preview_summary = preview_summary(&scoped);
            sections.preview_graphs = preview_graphs(&scoped);
            sections.preview_collapses = preview_collapses(&scoped);
            sections.next_steps = next_steps(&scoped, stack);
        }
        if let Some(submission) = &self.submission {
            sections.submission = submission_grid(submission);
            sections.submission_projection = submission_projection(submission);
            sections.submission_actions = submission_actions(submission);
        }
        StackBody::Sections(Box::new(sections))
    }

    fn title(&self, selected: &Stack, now: i64) -> StackTitle {
        let root = walk_order(selected)
            .first()
            .and_then(|index| fork_point(selected, &selected.nodes[*index].branch_name));
        StackTitle {
            name: stack_label(selected),
            provenance: provenance_chip(selected),
            updated: match self.refreshed_at {
                Some(at) => copy::stack_updated(&relative_long(now, at)),
                None => copy::STACK_NEVER_REFRESHED.to_owned(),
            },
            subtitle: copy::stack_built_on(
                &selected.trunk_branch,
                selected.nodes.len(),
                root.as_deref(),
            ),
        }
    }

    fn table_rows(
        &self,
        data: &StackPanelData,
        selected: &Stack,
        collapsed: &[String],
        pull_requests: &[PullRequestRowView],
    ) -> Vec<StackTableRow> {
        let focused = self.focused_index(selected);
        let paused: Vec<&str> = data
            .operations
            .iter()
            .filter(|operation| operation.stack_id == selected.id)
            .flat_map(paused_pauses)
            .map(|pause| pause.branch_name.as_str())
            .collect();
        let children = primary_children(selected);
        let hidden = hidden_branches(selected, collapsed);
        let (nodes, edges, kept) = pruned(selected, &hidden);
        stack_rails(&nodes, &edges)
            .into_iter()
            .enumerate()
            .map(|(position, (visible_index, rail))| {
                let index = kept[visible_index];
                let node = &selected.nodes[index];
                let below = descendants(&children, node.branch_name.as_str()).len();
                let outcome = data
                    .reconciliations
                    .iter()
                    .find(|row| row.branch_name == node.branch_name)
                    .map(|row| &row.outcome);
                let summary =
                    data.summaries.iter().find(|summary| summary.branch_name == node.branch_name);
                let linked = linked_pull_request(node, pull_requests);
                StackTableRow {
                    number: (position + 1).to_string(),
                    rail,
                    title: layer_title(node, summary),
                    branch: node.branch_name.clone(),
                    here: summary.is_some_and(|summary| summary.checked_out),
                    pull_request: pull_request_pill(node, summary),
                    linked: linked.cloned(),
                    open_pull_request: (linked.is_none() && node.provider_binding.is_none())
                        .then_some(StackAction::PreviewSubmission),
                    ci: linked.and_then(linked_ci).unwrap_or_else(|| ci_cell(summary)),
                    sync: sync_chip(outcome),
                    focused: focused == Some(index),
                    paused: paused.contains(&node.branch_name.as_str()),
                    select: StackAction::SelectBranch(index),
                    fold: (below > 0).then(|| StackFold {
                        collapsed: self.collapsed.contains(&node.branch_name),
                        toggle: StackAction::ToggleLane(index),
                        hidden: copy::stack_folded(below),
                    }),
                }
            })
            .collect()
    }

    fn inspector(&self, data: &StackPanelData, selected: &Stack) -> Option<StackInspector> {
        let index = self.focused_index(selected)?;
        let node = &selected.nodes[index];
        let order = walk_order(selected);
        let position = order.iter().position(|candidate| *candidate == index)?;
        let summary = data.summaries.iter().find(|summary| summary.branch_name == node.branch_name);
        let reconciled = data
            .reconciliations
            .iter()
            .find(|row| row.branch_name == node.branch_name)
            .map(|row| &row.outcome);
        let mut fields = vec![InspectorField {
            label: copy::STACK_FIELD_STATE,
            value: sync_chip(reconciled).label,
            copy: None,
        }];
        let mut push = |label: &'static str, value: Option<String>| {
            fields.extend(value.map(|value| InspectorField { label, value, copy: None }));
        };
        push(
            copy::STACK_FIELD_FROZEN,
            selected
                .frozen_branches
                .contains(&node.branch_name)
                .then(|| copy::STACK_FROZEN_VALUE.to_owned()),
        );
        push(
            copy::STACK_FIELD_PARENT,
            Some(match primary_parent(selected, &node.branch_name) {
                Some(edge) => edge.parent_branch.clone(),
                None => selected.trunk_branch.clone(),
            }),
        );
        push(copy::STACK_FIELD_FORK_POINT, fork_point(selected, &node.branch_name));
        push(copy::STACK_FIELD_TIP, Some(short_oid(&node.tip_oid)));
        push(
            copy::STACK_FIELD_CHILDREN,
            Some(child_count(selected, &node.branch_name).to_string()),
        );
        push(
            copy::STACK_FIELD_DESCENDANTS,
            Some(
                descendants(&primary_children(selected), node.branch_name.as_str())
                    .len()
                    .to_string(),
            ),
        );
        push(
            copy::STACK_FIELD_BASE,
            node.provider_binding.as_ref().map(|binding| binding.target_branch.clone()),
        );
        push(
            copy::STACK_FIELD_AHEAD_BEHIND,
            summary.map(|summary| copy::stack_ahead_behind_compact(summary.ahead, summary.behind)),
        );
        Some(StackInspector {
            title: layer_title(node, summary),
            branch: node.branch_name.clone(),
            gate: join_gate(selected, &node.branch_name, reconciled),
            pull_request: match &node.provider_binding {
                Some(binding) => copy::stack_pull_request_line(binding.change_request_number),
                None => copy::STACK_NO_PULL_REQUEST_YET.to_owned(),
            },
            checkout: checkout_action(summary, index),
            open_pull_request: node
                .provider_binding
                .is_some()
                .then_some(StackAction::OpenPullRequest(index)),
            fields,
            order: order
                .iter()
                .enumerate()
                .map(|(number, candidate)| StackOrderRow {
                    number: (number + 1).to_string(),
                    branch: selected.nodes[*candidate].branch_name.clone(),
                    selected: *candidate == index,
                    select: StackAction::SelectBranch(*candidate),
                })
                .collect(),
            position: copy::stack_layer_position(position + 1, order.len()),
            can_previous: position > 0,
            can_next: position + 1 < order.len(),
        })
    }

    fn stack_entries(
        &self,
        data: &StackPanelData,
        pull_requests: &[PullRequestRowView],
    ) -> Vec<StackCard> {
        let selected = data.selected.as_ref().map(|stack| stack.id.as_str());
        data.listing
            .stacks
            .iter()
            .enumerate()
            .map(|(index, stack)| {
                let chosen = selected == Some(stack.id.as_str());
                let linked: Vec<&PullRequestRowView> = stack
                    .nodes
                    .iter()
                    .filter_map(|node| linked_pull_request(node, pull_requests))
                    .collect();
                StackCard {
                    name: stack_label(stack),
                    detail: copy::stack_layers_on(stack.nodes.len(), &stack.trunk_branch),
                    status: latest_operation(data, stack).map(operation_status),
                    sync: chosen.then(|| sync_summary(data)).flatten(),
                    ci: aggregate_ci(&linked),
                    pull_requests: linked.into_iter().cloned().collect(),
                    selected: chosen,
                    action: StackAction::Select(index),
                }
            })
            .collect()
    }

    fn branch_entries(&self, data: &StackPanelData, selected: &Stack) -> Vec<StackBranchRow> {
        let focused = self.focused_index(selected);
        stack_rails(&selected.nodes, &selected.edges)
            .into_iter()
            .map(|(index, rail)| {
                let node = &selected.nodes[index];
                let summary =
                    data.summaries.iter().find(|summary| summary.branch_name == node.branch_name);
                let outcome = data
                    .reconciliations
                    .iter()
                    .find(|row| row.branch_name == node.branch_name)
                    .map(|row| &row.outcome);
                let locatable = summary.is_some_and(|summary| {
                    summary.tip_oid.is_some() && summary.unavailable.is_none()
                });
                let listed = summary.is_some_and(|summary| !summary.commits.is_empty());
                let expanded = self.expanded.contains(&node.branch_name);
                let mut actions: Vec<_> = checkout_action(summary, index)
                    .map(|action| (action, copy::STACK_ACTION_CHECKOUT))
                    .into_iter()
                    .collect();
                let resolvable = matches!(outcome, Some(StackNodeOutcome::Conflicted))
                    && self.latest_paused(data).is_some_and(|operation| {
                        paused_pauses(operation)
                            .iter()
                            .any(|pause| pause.branch_name == node.branch_name)
                    });
                if resolvable {
                    actions.push((StackAction::ResolveBranch(index), copy::STACK_ACTION_RESOLVE));
                }
                if matches!(outcome, Some(StackNodeOutcome::ParentMerged { .. })) {
                    actions.push((StackAction::CheckUpstream, copy::STACK_ACTION_REVIEW_MERGE));
                }
                if tip_adoptable(summary, outcome) {
                    actions.push((StackAction::AdoptTip(index), copy::STACK_ACTION_ADOPT_TIP));
                }
                if locatable {
                    actions.push((StackAction::History(index), copy::STACK_ACTION_HISTORY));
                }
                if locatable && summary.is_some_and(|summary| summary.base_oid.is_some()) {
                    actions.push((StackAction::OpenDiff(index), copy::STACK_ACTION_OPEN_DIFF));
                }
                if node.provider_binding.is_some() {
                    actions.push((StackAction::OpenPullRequest(index), copy::STACK_ACTION_OPEN_PR));
                }
                actions.push((StackAction::CopyName(index), copy::STACK_ACTION_COPY_NAME));
                if listed {
                    actions.push((
                        StackAction::ToggleCommits(index),
                        if expanded {
                            copy::STACK_ACTION_HIDE_COMMITS
                        } else {
                            copy::STACK_ACTION_SHOW_COMMITS
                        },
                    ));
                }
                let commits = match summary {
                    Some(summary) if expanded => summary
                        .commits
                        .iter()
                        .enumerate()
                        .map(|(position, commit)| StackCommitLine {
                            short_oid: short_oid(&commit.oid),
                            subject: commit.subject.clone(),
                            action: StackAction::HistoryCommit(index, position),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let focused = focused == Some(index);
                StackBranchRow {
                    label: node.branch_name.clone(),
                    detail: branch_detail(summary),
                    chips: branch_chips(node, summary, outcome),
                    actions: if focused { actions } else { Vec::new() },
                    focused,
                    select: StackAction::SelectBranch(index),
                    rail,
                    commits,
                    more_commits: expanded
                        && summary.is_some_and(|summary| summary.commits_truncated),
                }
            })
            .collect()
    }

    pub fn toggle_commits(&mut self, index: usize) -> Result<(), StackRefusal> {
        let name =
            self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)?.branch_name.clone();
        toggle_member(&mut self.expanded, name);
        Ok(())
    }

    pub fn toggle_restore(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self
            .data
            .as_ref()
            .and_then(|data| data.restore_points.get(index))
            .ok_or(StackRefusal::UnknownRow)?
            .operation_id
            .as_str()
            .to_owned();
        toggle_member(&mut self.expanded_restores, id);
        Ok(())
    }

    pub fn toggle_restore_overflow(&mut self) {
        self.all_restores = !self.all_restores;
    }

    pub fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
    }

    pub fn close_menu(&mut self) {
        self.menu_open = false;
    }

    pub fn toggle_candidate_overflow(&mut self) {
        self.all_candidates = !self.all_candidates;
    }

    pub fn toggle_recoveries(&mut self) {
        self.show_recoveries = !self.show_recoveries;
    }

    pub fn toggle_operation(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self.operation(index)?.id.as_str().to_owned();
        toggle_member(&mut self.expanded_operations, id);
        Ok(())
    }

    pub fn toggle_lane(&mut self, index: usize) -> Result<(), StackRefusal> {
        let name =
            self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)?.branch_name.clone();
        toggle_member(&mut self.collapsed, name.clone());
        let stack = self.selected()?;
        let focus_hidden = self
            .focus
            .as_ref()
            .is_some_and(|focus| hidden_branches(stack, &self.collapsed).contains(focus));
        if focus_hidden {
            self.focus = Some(name);
        }
        Ok(())
    }

    fn visible_restores(&self, data: &StackPanelData) -> usize {
        if self.all_restores { data.restore_points.len() } else { RESTORE_POINT_VISIBLE_LIMIT }
    }

    fn candidate_overflow(&self, data: &StackPanelData) -> Option<String> {
        let total = data.listing.candidates.len() + data.remote.stacks.len();
        (total > CANDIDATE_VISIBLE_LIMIT).then(|| match self.all_candidates {
            true => copy::SHOW_FEWER.to_owned(),
            false => copy::show_all(total),
        })
    }

    fn restore_overflow(&self, data: &StackPanelData) -> Option<String> {
        (data.restore_points.len() > RESTORE_POINT_VISIBLE_LIMIT).then(|| {
            if self.all_restores {
                copy::SHOW_FEWER.to_owned()
            } else {
                copy::show_all(data.restore_points.len())
            }
        })
    }

    pub fn history_oid(&self, index: usize, commit: Option<usize>) -> Result<String, StackRefusal> {
        let summary = self.summary_for(index)?;
        match commit {
            Some(position) => summary
                .commits
                .get(position)
                .map(|commit| commit.oid.clone())
                .ok_or(StackRefusal::UnknownRow),
            None => summary.tip_oid.clone().ok_or(StackRefusal::UnknownRow),
        }
    }

    fn node(&self, index: usize) -> Result<&StackNode, StackRefusal> {
        self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)
    }

    fn summary_for(&self, index: usize) -> Result<&StackBranchSummary, StackRefusal> {
        let name = &self.node(index)?.branch_name;
        self.data
            .as_ref()
            .and_then(|data| data.summaries.iter().find(|summary| &summary.branch_name == name))
            .ok_or(StackRefusal::UnknownRow)
    }

    pub fn diff_oids(&self, index: usize) -> Result<(String, String), StackRefusal> {
        let summary = self.summary_for(index)?;
        match (&summary.base_oid, &summary.tip_oid, summary.unavailable) {
            (Some(base), Some(tip), None) => Ok((base.clone(), tip.clone())),
            _ => Err(StackRefusal::NoDiff),
        }
    }

    pub fn branch_name(&self, index: usize) -> Result<String, StackRefusal> {
        Ok(self.node(index)?.branch_name.clone())
    }

    pub fn adopt_tip_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let node = self.node(index)?;
        let summary = self.summary_for(index)?;
        let outcome = self
            .data
            .as_ref()
            .and_then(|data| {
                data.reconciliations.iter().find(|row| row.branch_name == node.branch_name)
            })
            .map(|row| &row.outcome);
        if !tip_adoptable(Some(summary), outcome) {
            return Err(StackRefusal::NoAdoptableTip);
        }
        let tip = summary.tip_oid.clone().ok_or(StackRefusal::NoAdoptableTip)?;
        let mut stack = self.selected()?.clone();
        stack.nodes.get_mut(index).ok_or(StackRefusal::UnknownRow)?.tip_oid = tip;
        Ok(StackPlan::AdoptTip(stack))
    }

    pub fn pull_request_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let binding = self.node(index)?.provider_binding.clone();
        binding.map(StackPlan::OpenPullRequest).ok_or(StackRefusal::NoPullRequest)
    }

    pub fn selection_for(&self, index: usize) -> Result<String, StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let stack = data.listing.stacks.get(index).ok_or(StackRefusal::UnknownRow)?;
        Ok(stack.id.as_str().to_owned())
    }

    fn selected(&self) -> Result<&Stack, StackRefusal> {
        self.data.as_ref().and_then(|data| data.selected.as_ref()).ok_or(StackRefusal::NoSelection)
    }

    fn operation(&self, index: usize) -> Result<&StackOperation, StackRefusal> {
        self.data
            .as_ref()
            .and_then(|data| all_operations(data).nth(index))
            .ok_or(StackRefusal::UnknownRow)
    }

    pub fn confirmation(&self) -> Option<ManagementConfirmation> {
        match self.pending.as_ref()? {
            Pending::Apply(stack, _) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_APPLY_TITLE,
                warning: copy::STACK_CONFIRM_APPLY_WARNING,
                confirm: copy::STACK_ACTION_APPLY,
                subject: stack_label(stack),
            }),
            Pending::Abort(id) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_ABORT_TITLE,
                warning: copy::STACK_CONFIRM_ABORT_WARNING,
                confirm: copy::STACK_ACTION_ABORT,
                subject: id.clone(),
            }),
            Pending::Submit(preview) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_SUBMIT_TITLE,
                warning: copy::STACK_CONFIRM_SUBMIT_WARNING,
                confirm: copy::STACK_ACTION_SUBMIT,
                subject: self.submit_subject(preview),
            }),
            Pending::Import(tool, preview) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_IMPORT_TITLE,
                warning: copy::STACK_CONFIRM_IMPORT_WARNING,
                confirm: copy::STACK_IMPORTS,
                subject: copy::stack_import_subject(
                    &copy::stack_import_label(*tool),
                    preview.stacks.len(),
                    &moved_branches(preview),
                ),
            }),
            Pending::RefreshCheckout(_, label) => Some(ManagementConfirmation {
                title: copy::STACK_ACTION_REFRESH_CHECKOUT,
                warning: copy::STACK_CONFIRM_REFRESH_WARNING,
                confirm: copy::STACK_CONFIRM_REFRESH,
                subject: label.clone(),
            }),
            Pending::Restore(_, label) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_RESTORE_TITLE,
                warning: copy::STACK_CONFIRM_RESTORE_WARNING,
                confirm: copy::STACK_ACTION_RESTORE,
                subject: label.clone(),
            }),
        }
    }

    fn submit_subject(&self, preview: &StackSubmissionPreview) -> String {
        match (&preview.root_branch, self.selected()) {
            (Some(root), _) => root.clone(),
            (None, Ok(stack)) => stack_label(stack),
            (None, Err(_)) => copy::stack_branch_count(preview.layers_bottom_to_top.len()),
        }
    }

    pub fn cancel_label(&self) -> &'static str {
        match self.pending {
            Some(Pending::RefreshCheckout(..)) => copy::STACK_CONFIRM_REFRESH_CANCEL,
            _ => copy::CANCEL,
        }
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn confirm(&mut self) -> Option<StackPlan> {
        match self.pending.take()? {
            Pending::Apply(stack, preview) => Some(StackPlan::Apply(*stack, preview)),
            Pending::Abort(id) => Some(StackPlan::Abort(id)),
            Pending::Restore(id, _) => Some(StackPlan::Restore(id)),
            Pending::RefreshCheckout(id, _) => Some(StackPlan::RefreshCheckout(id)),
            Pending::Submit(preview) => Some(StackPlan::Submit(preview)),
            Pending::Import(tool, preview) => Some(StackPlan::Import(tool, preview)),
        }
    }

    pub fn request_apply(&mut self) -> Result<(), StackRefusal> {
        let preview = self.preview.clone().ok_or(StackRefusal::NoPreview)?;
        let stack = self.selected()?.clone();
        self.pending = Some(Pending::Apply(Box::new(stack), Box::new(preview)));
        Ok(())
    }

    pub fn request_submit(&mut self) -> Result<(), StackRefusal> {
        let preview = self.submission.clone().ok_or(StackRefusal::NoSubmission)?;
        self.pending = Some(Pending::Submit(Box::new(preview)));
        Ok(())
    }

    pub fn request_import(&mut self, index: usize) -> Result<(), StackRefusal> {
        let offer = self.imports.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pending = Some(Pending::Import(offer.tool, Box::new(offer.preview.clone())));
        Ok(())
    }

    pub fn recover_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        Ok(StackPlan::RecoverSubmission(operation.stack_id.as_str().to_owned()))
    }

    pub fn request_abort(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self.operation(index)?.id.as_str().to_owned();
        self.pending = Some(Pending::Abort(id));
        Ok(())
    }

    pub fn request_refresh_checkout(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let point = data.restore_points.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pending = Some(Pending::RefreshCheckout(
            point.operation_id.as_str().to_owned(),
            restore_label(data, point),
        ));
        Ok(())
    }

    pub fn request_restore(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let point = data.restore_points.get(index).ok_or(StackRefusal::UnknownRow)?;
        if let StackRestorePointStatus::Refused { reason } = &point.status {
            return Err(StackRefusal::RestoreRefused(*reason));
        }
        self.pending = Some(Pending::Restore(
            point.operation_id.as_str().to_owned(),
            restore_label(data, point),
        ));
        Ok(())
    }

    pub fn preview_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::Preview(self.selected()?.clone(), None))
    }

    pub fn preview_submission_of(&mut self, stack_id: String) {
        self.submission_preview_target = Some(stack_id);
    }

    pub fn wanted_stack_id(&self) -> Option<String> {
        self.submission_preview_target.clone().or_else(|| self.selected_id())
    }

    pub fn take_submission_preview_request(&mut self) -> bool {
        let target = self.submission_preview_target.take();
        target.is_some() && target == self.selected_id()
    }

    pub fn submission_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::PreviewSubmission(self.selected()?.id.clone(), None))
    }

    pub fn submit_subtree_plan(&self) -> Result<StackPlan, StackRefusal> {
        let stack = self.selected()?;
        let index = self.focused_index(stack).ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::PreviewSubmission(
            stack.id.clone(),
            Some(stack.nodes[index].branch_name.clone()),
        ))
    }

    pub fn upstream_plan(&mut self) -> Result<StackPlan, StackRefusal> {
        let plan = self.scan_plan(0)?;
        self.pending_scan_rounds = 0;
        Ok(plan)
    }

    pub fn continue_upstream_plan(&mut self) -> Result<StackPlan, StackRefusal> {
        let rounds = self.upstream_scan_rounds.saturating_add(1);
        let plan = self.scan_plan(rounds)?;
        self.pending_scan_rounds = rounds;
        Ok(plan)
    }

    fn scan_plan(&self, rounds: usize) -> Result<StackPlan, StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let start = STACK_UPSTREAM_MERGE_SCAN_LIMIT.saturating_mul(rounds);
        let end = start.saturating_add(STACK_UPSTREAM_MERGE_SCAN_LIMIT);
        Ok(StackPlan::CheckUpstream(
            data.listing.stacks.clone(),
            data.summaries.clone(),
            start..end,
        ))
    }

    pub fn upstream_stack_id(&self) -> Result<String, StackRefusal> {
        let banner = self
            .upstream
            .as_ref()
            .and_then(|check| check.banner.as_ref())
            .ok_or(StackRefusal::NoUpstream)?;
        Ok(banner.plan.stack_id.clone())
    }

    pub fn reparent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let banner = self
            .upstream
            .as_ref()
            .and_then(|check| check.banner.as_ref())
            .ok_or(StackRefusal::NoUpstream)?;
        Ok(StackPlan::Reparent(Box::new(banner.plan.clone())))
    }

    pub fn subtree_plan(&self) -> Result<StackPlan, StackRefusal> {
        let stack = self.selected()?;
        let index = self.focused_index(stack).ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::Preview(stack.clone(), Some(stack.nodes[index].branch_name.clone())))
    }

    pub fn continue_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        let branch_name =
            paused_branch(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        Ok(StackPlan::Continue { operation_id: operation.id.as_str().to_owned(), branch_name })
    }

    pub fn skip_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        let branch_name =
            paused_branch(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        Ok(StackPlan::Skip { operation_id: operation.id.as_str().to_owned(), branch_name })
    }

    pub fn adopt_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let candidate = self
            .data
            .as_ref()
            .and_then(|data| data.listing.candidates.get(index))
            .ok_or(StackRefusal::UnknownRow)?;
        let into_stack_id = match candidate.overlapping_stack_ids.as_slice() {
            [] => None,
            [target] => Some(target.as_str().to_owned()),
            _ => return Err(StackRefusal::AmbiguousAdopt),
        };
        Ok(StackPlan::Adopt(candidate.stack.id.as_str().to_owned(), into_stack_id))
    }

    fn remote_stack(&self, index: usize) -> Result<(&str, &RemoteStack), StackRefusal> {
        let remote = &self.data.as_ref().ok_or(StackRefusal::UnknownRow)?.remote;
        let name = remote.remote_name.as_deref().ok_or(StackRefusal::UnknownRow)?;
        let stack = remote.stacks.get(index).ok_or(StackRefusal::UnknownRow)?;
        Ok((name, stack))
    }

    pub fn remote_checkout_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let (remote_name, stack) = self.remote_stack(index)?;
        let tip = stack.branches.last().ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::Checkout(format!(
            "{REMOTE_BRANCH_REF_PREFIX}{remote_name}/{}",
            tip.branch_name
        )))
    }

    pub fn remote_adopt_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let (remote_name, stack) = self.remote_stack(index)?;
        Ok(StackPlan::AdoptRemote {
            remote_name: remote_name.to_owned(),
            branches: stack.branches.iter().map(|branch| branch.branch_name.clone()).collect(),
        })
    }

    pub fn checkout_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::Checkout(self.node(index)?.branch_name.clone()))
    }

    pub fn rename_plan(&self) -> Result<StackPlan, StackRefusal> {
        let id = self.renaming.as_ref().ok_or(StackRefusal::NoSelection)?;
        let stack = self
            .data
            .as_ref()
            .and_then(|data| data.listing.stacks.iter().find(|stack| stack.id == *id))
            .ok_or(StackRefusal::UnknownRow)?
            .clone();
        let name = self.name_draft.trim();
        if name.is_empty() {
            return Err(StackRefusal::Rename);
        }
        Ok(StackPlan::Rename(stack, name.to_owned()))
    }
}
