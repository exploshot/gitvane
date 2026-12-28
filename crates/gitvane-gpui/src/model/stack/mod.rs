mod land;
mod state;

pub use land::{StackLandDialog, StackLandLine, landing_summary};

use std::path::PathBuf;

use gitvane_core::remote_stacks::{RemoteStack, RemoteStackGap};
use gitvane_core::stack_commands::{ReparentStackPlan, STACK_UPSTREAM_MERGE_SCAN_LIMIT};
use gitvane_core::stack_land::{
    RememberedLanding, StackLandAction, StackLandApproval, StackLandOffer, StackLandPreview,
    StackLandReceipt, StackLandRun, StackLandState, StackLandStop,
};
use gitvane_core::stack_panel::{StackImportOffer, StackPanelData, StackUpstreamMergeCheck};
use gitvane_core::stack_plan::{owned_branches, stack_order};
use gitvane_core::stack_submission::ConfirmedSubmission;
use shared_types::agent_runtime::AgentRunId;
use shared_types::check_outcome::CheckOutcome;
use shared_types::{
    ConflictAgentDraft, ConflictAgentLane, ConflictAgentProposal, ForeignStackTool,
    PrReviewDecision, RepositoryUnavailableReason, Stack, StackAffectedRef, StackBranchPullRequest,
    StackBranchSummary, StackBranchUnavailable, StackEdge, StackId, StackImportOutcome,
    StackImportPreview, StackMembershipChoice, StackMembershipKeep, StackMergeDetection,
    StackMergeKind, StackMergePatchPairing, StackNode, StackNodeOutcome, StackNodePreview,
    StackNodePreviewVerdict, StackOperation, StackOperationKind, StackOperationState, StackPause,
    StackPauseReason, StackPreview, StackPreviewEdge, StackProjectedChain, StackProvenance,
    StackResolutionTier, StackRestorePoint, StackRestorePointRefusal, StackRestorePointStatus,
    StackStepAction, StackStepState, StackSubmissionAction, StackSubmissionOutcome,
    StackSubmissionPreview, StackSubmissionReceipt, StackSubmissionRejection,
    StackSubmissionRemoteTip, StackSyntheticAnchorVerdict,
};
use std::collections::{BTreeMap, BTreeSet};
use workspace_runtime::graph_rows::RowRail;

use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::DisplayRail;
use crate::model::OpenPullRequest;
use crate::model::pull_requests::CiCounts;
use crate::model::stack_operation::{
    AgentLane, AgentTrack, agent_entries, pause_detail, pause_entries, selected_pause,
    step_entries, tier_label,
};
use crate::model::times::relative_long;
use crate::model::{
    InspectorField, LoadGate, ManagementConfirmation, PullRequestRowView, SidebarKey,
    cursor_target, short_oid, stack_rails, state_pill,
};

const MILLIS_PER_SECOND: i64 = 1000;
const RESTORE_POINT_VISIBLE_LIMIT: usize = 3;
const CANDIDATE_VISIBLE_LIMIT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackAction {
    Refresh,
    Select(usize),
    Preview,
    PreviewSubtree,
    PreviewSubmission,
    SubmitSubtree,
    Submit,
    ToggleDraft,
    PreviewLand,
    ContinueLand,
    StopLanding,
    ForgetLanding,
    ConfirmLand,
    CancelLand,
    CheckUpstream,
    ContinueUpstreamScan,
    ReparentUpstream,
    SelectUpstreamStack,
    DismissUpstream,
    SetMode(StackMode),
    SelectBranch(usize),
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
    ShowPullRequest(u64),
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

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StackMode {
        #[default]
        Native => (copy::STACK_MODE_NATIVE,),
        Tree => (copy::STACK_MODE_TREE,),
        Overview => (copy::STACK_MODE_OVERVIEW,),
    }
    label: &'static str = 0;
}

impl StackMode {
    pub const ALL: [StackMode; 3] = [Self::Native, Self::Tree, Self::Overview];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackPlan {
    Preview(Stack, Option<String>),
    PreviewSubmission(StackId, Option<String>),
    Submit(Box<ConfirmedSubmission>),
    PreviewLand(StackId),
    Land(Box<StackLandOffer>, StackLandStop),
    ContinueLanding(Box<StackLandApproval>, StackLandStop),
    ReadLayer(Box<StackLandPreview>, u64),
    ForgetLanding(StackId),
    MarkMerged { stack_id: String, branch_name: String },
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
    CheckoutRemote { remote_name: String, branch_name: String },
    AdoptTip(Stack),
}

impl StackPlan {
    pub fn landing_stop(&self) -> Option<StackLandStop> {
        match self {
            Self::Land(_, stop) | Self::ContinueLanding(_, stop) => Some(stop.clone()),
            _ => None,
        }
    }

    pub fn waited_on(&self) -> Option<u64> {
        match self {
            Self::ContinueLanding(approval, _) => approval.queued,
            _ => None,
        }
    }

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
            Self::PreviewLand(_) => copy::JOB_PREVIEWING_LAND,
            Self::Land(..) | Self::ContinueLanding(..) => copy::JOB_LANDING_STACK,
            Self::ReadLayer(..) => copy::JOB_READING_QUEUED_LAYER,
            Self::ForgetLanding(_) => copy::JOB_FORGETTING_LANDING,
            Self::MarkMerged { .. } => copy::JOB_MARKING_MERGED,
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
            Self::CheckoutRemote { .. } => copy::JOB_CHECKING_OUT_STACK_BRANCH,
            Self::AdoptTip(_) => copy::JOB_ADOPTING_TIP,
        }
    }

    pub fn failure(&self) -> &'static str {
        match self {
            Self::Preview(..) => copy::STACK_PREVIEW_FAILED,
            Self::PreviewSubmission(..) => copy::STACK_SUBMISSION_PREVIEW_FAILED,
            Self::Submit(_) => copy::STACK_SUBMIT_FAILED,
            Self::PreviewLand(_) => copy::STACK_LAND_PREVIEW_FAILED,
            Self::Land(..) | Self::ContinueLanding(..) => copy::STACK_LAND_FAILED,
            Self::ReadLayer(..) => copy::STACK_READ_LAYER_FAILED,
            Self::ForgetLanding(_) => copy::STACK_FORGET_LANDING_FAILED,
            Self::MarkMerged { .. } => copy::STACK_MARK_MERGED_FAILED,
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
            Self::CheckoutRemote { .. } => copy::STACK_CHECKOUT_FAILED,
            Self::AdoptTip(_) => copy::STACK_ADOPT_TIP_FAILED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackOutcome {
    Previewed(Box<StackPreview>),
    SubmissionPreviewed(Box<StackSubmissionPreview>),
    Submitted(Box<StackSubmissionReceipt>),
    LandPreviewed(Box<StackLandOffer>),
    Landed(Box<StackLandRun>),
    LayerRead(u64, OpenPullRequest),
    Recovered,
    CheckoutsRefreshed(usize),
    Imported(Box<StackImportOutcome>),
    UpstreamChecked(Box<StackUpstreamMergeCheck>),
    ConflictAgentStarted(AgentRunId),
    ConflictAgentSettled,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackFollowUp {
    Submission,
    Restack,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StackRefusal {
        NoSelection => (copy::STACK_REFUSAL_NO_SELECTION,),
        NoPreview => (copy::STACK_REFUSAL_NO_PREVIEW,),
        Rename => (copy::STACK_REFUSAL_RENAME,),
        NoPause => (copy::STACK_REFUSAL_NO_PAUSE,),
        NoWorktree => (copy::STACK_REFUSAL_NO_WORKTREE,),
        UnknownRow => (copy::STACK_REFUSAL_UNKNOWN_ROW,),
        AmbiguousAdopt => (copy::STACK_REFUSAL_AMBIGUOUS_ADOPT,),
        NoSubmission => (copy::STACK_REFUSAL_NO_SUBMISSION,),
        NoUpstream => (copy::STACK_REFUSAL_NO_UPSTREAM,),
        NoDiff => (copy::STACK_REFUSAL_NO_DIFF,),
        NoPullRequest => (copy::STACK_REFUSAL_NO_PR,),
        NoAdoptableTip => (copy::STACK_REFUSAL_NO_ADOPTABLE_TIP,),
        NoImportable => (copy::STACK_REFUSAL_NO_IMPORTABLE,),
        NoAgentProposal => (copy::STACK_REFUSAL_NO_AGENT_PROPOSAL,),
        LandingWaiting => (copy::STACK_REFUSAL_LANDING_WAITING,),
        RestoreRefused(reason: StackRestorePointRefusal) => (restore_refusal_label(reason),),
    }
    line: &'static str = 0;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackEntry {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(StackAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackCandidateNumber {
    pub number: i32,
    pub linked: Option<PullRequestRowView>,
    pub show: Option<StackAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackCandidateRow {
    pub title: Option<String>,
    pub author: Option<String>,
    pub numbers: Vec<StackCandidateNumber>,
    pub branches: Vec<(String, usize)>,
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
    pub oid: String,
    pub short_oid: String,
    pub subject: String,
    pub action: StackAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackChip {
    pub label: String,
    pub tone: BadgeTone,
    pub empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackBranchRow {
    pub label: String,
    pub detail: Option<String>,
    pub chips: Vec<StackChip>,
    pub actions: Vec<(StackAction, &'static str)>,
    pub focused: bool,
    pub select: StackAction,
    pub rail: DisplayRail,
    pub commits: Vec<StackCommitLine>,
    pub more_commits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackOverviewGroup {
    pub title: &'static str,
    pub chips: Vec<(StackChip, Option<StackAction>)>,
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
    pub rail: DisplayRail,
    pub title: String,
    pub branch: String,
    pub here: bool,
    pub pull_request: StackChip,
    pub linked: Option<PullRequestRowView>,
    pub preview_submission: Option<StackAction>,
    pub show_pull_request: Option<StackAction>,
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
    pub rail: DisplayRail,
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
    pub branch_trunk: Option<StackTrunkRow>,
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
    pub candidate_total: usize,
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
    pub draft: bool,
    pub can_land: bool,
    pub can_continue_land: bool,
    pub can_stop_landing: bool,
    pub can_forget_landing: bool,
    pub land_dialog: Option<StackLandDialog>,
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
    MarkMerged { stack_id: String, branch_name: String, subject: String },
}

#[derive(Debug, Default)]
pub struct StackModel {
    data: Option<StackPanelData>,
    imports: Vec<StackImportOffer>,
    imports_detected: bool,
    import_review: Option<usize>,
    preview: Option<StackPreview>,
    submission: Option<StackSubmissionPreview>,
    draft: bool,
    land_offer: Option<(StackLandOffer, String)>,
    landed: Option<StackLandReceipt>,
    landing: Option<land::Landing>,
    landings: BTreeMap<StackId, land::LandingMemory>,
    preview_target: Option<(String, StackFollowUp)>,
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
    saved: &[Stack],
    trunk: Option<&str>,
) -> StackCandidateRow {
    let branches: Vec<_> = std::iter::once(candidate.stack.trunk_branch.as_str())
        .chain(candidate.stack.nodes.iter().map(|node| node.branch_name.as_str()))
        .map(|name| (name.to_owned(), crate::theme::branch_color_index(name, trunk)))
        .collect();
    let overlaps: Vec<&str> =
        candidate.overlapping_stack_ids.iter().map(|id| id.as_str()).collect();
    let (mut detail, mut actions) = match overlaps.is_empty() {
        true => (String::new(), vec![(StackAction::Adopt(index), copy::STACK_ACTION_ADOPT)]),
        false => (
            copy::stack_candidate_overlap(&overlaps.join(copy::LIST_SEPARATOR)),
            match overlaps.len() <= copy::STACK_CANDIDATE_MAX_ADOPT_OVERLAPS {
                true => vec![(StackAction::Adopt(index), copy::STACK_ACTION_ADOPT_INTO)],
                false => Vec::new(),
            },
        ),
    };
    let mut branches = branches;
    if let [id] = candidate.overlapping_stack_ids.as_slice()
        && let Some(existing) = saved.iter().find(|stack| &stack.id == id)
    {
        let added: Vec<_> = candidate
            .stack
            .nodes
            .iter()
            .filter(|node| {
                !existing.nodes.iter().any(|saved| saved.branch_name == node.branch_name)
            })
            .collect();
        if let [node] = added.as_slice()
            && existing.trunk_branch == candidate.stack.trunk_branch
            && existing.nodes.iter().all(|saved| {
                candidate.stack.nodes.iter().any(|other| other.branch_name == saved.branch_name)
            })
            && existing
                .edges
                .iter()
                .map(|edge| (&edge.child_branch, &edge.parent_branch, edge.primary))
                .collect::<std::collections::BTreeSet<_>>()
                == candidate
                    .stack
                    .edges
                    .iter()
                    .filter(|edge| edge.child_branch != node.branch_name)
                    .map(|edge| (&edge.child_branch, &edge.parent_branch, edge.primary))
                    .collect()
            && let Some(edge) = candidate.stack.edges.iter().find(|edge| {
                edge.primary
                    && edge.child_branch == node.branch_name
                    && existing.nodes.iter().any(|saved| saved.branch_name == edge.parent_branch)
            })
        {
            detail = copy::stack_candidate_addition(&edge.parent_branch);
            actions = vec![(StackAction::Adopt(index), copy::STACK_ACTION_ADD)];
            branches.retain(|(name, _)| name == &node.branch_name);
        }
    }
    let title = branches.last().map(|(name, _)| name.clone());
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

fn remote_candidate_row(
    index: usize,
    stack: &RemoteStack,
    pull_requests: &[PullRequestRowView],
    trunk: Option<&str>,
) -> StackCandidateRow {
    let branches = std::iter::once(stack.trunk_branch.as_str())
        .chain(stack.branches.iter().map(|branch| branch.branch_name.as_str()))
        .map(|name| (name.to_owned(), crate::theme::branch_color_index(name, trunk)))
        .collect();
    let authors: BTreeSet<&str> =
        stack.branches.iter().filter_map(|branch| branch.author.as_deref()).collect();
    StackCandidateRow {
        title: stack.branches.last().map(|branch| branch.title.clone()),
        author: (!authors.is_empty())
            .then(|| authors.into_iter().collect::<Vec<_>>().join(copy::LIST_SEPARATOR)),
        numbers: stack
            .branches
            .iter()
            .map(|branch| StackCandidateNumber {
                number: branch.number,
                show: u64::try_from(branch.number).ok().map(StackAction::ShowPullRequest),
                linked: pull_requests
                    .iter()
                    .find(|row| i64::try_from(row.number) == Ok(i64::from(branch.number)))
                    .cloned(),
            })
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

fn outcome_state_label(outcome: Option<&StackNodeOutcome>) -> &'static str {
    match outcome {
        Some(outcome) => outcome_label(outcome),
        None => copy::STACK_OUTCOME_UNKNOWN,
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
    parts.join(copy::DOT_SEPARATOR)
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

pub(super) fn review_tone(decision: PrReviewDecision) -> BadgeTone {
    match decision {
        PrReviewDecision::Approved => BadgeTone::Success,
        PrReviewDecision::ChangesRequested => BadgeTone::Danger,
        PrReviewDecision::ReviewRequired => BadgeTone::Warning,
    }
}

fn chip(label: impl Into<String>, tone: BadgeTone) -> StackChip {
    StackChip { label: label.into(), tone, empty: false }
}

fn branch_chips(
    node: &StackNode,
    summary: Option<&StackBranchSummary>,
    outcome: Option<&StackNodeOutcome>,
) -> Vec<StackChip> {
    let mut chips = vec![chip(outcome_state_label(outcome), outcome_tone(outcome))];
    match live_pull_request(summary) {
        Some(request) if node.provider_binding.is_some() => {
            let pill = state_pill(&request.state);
            chips.push(chip(pill.label, pill.tone));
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

fn shown_pull_request(
    node: &StackNode,
    summary: Option<&StackBranchSummary>,
) -> Option<StackAction> {
    live_pull_request(summary)?;
    let binding = node.provider_binding.as_ref()?;
    Some(StackAction::ShowPullRequest(binding.change_request_number))
}

fn pull_request_pill(node: &StackNode, summary: Option<&StackBranchSummary>) -> StackChip {
    let Some(binding) = &node.provider_binding else {
        return chip(copy::STACK_NO_PR, BadgeTone::Neutral);
    };
    match live_pull_request(summary) {
        Some(request) => chip(
            copy::stack_pull_request_chip(binding.change_request_number),
            state_pill(&request.state).tone,
        ),
        None => chip(copy::STACK_PR_UNAVAILABLE, BadgeTone::Warning),
    }
}

fn ci_chip(status: &str) -> StackChip {
    match CheckOutcome::of(status) {
        CheckOutcome::Passed => chip(copy::REVIEW_CHECK_PASSED, BadgeTone::Success),
        CheckOutcome::Failed => chip(copy::REVIEW_CHECK_FAILED, BadgeTone::Danger),
        CheckOutcome::Cancelled => chip(copy::REVIEW_CHECK_CANCELLED, BadgeTone::Warning),
        CheckOutcome::Neutral => chip(copy::REVIEW_CHECK_NEUTRAL, BadgeTone::Neutral),
        CheckOutcome::Running => chip(copy::REVIEW_CHECK_RUNNING, BadgeTone::Info),
        CheckOutcome::Pending => chip(copy::STACK_CI_PENDING, BadgeTone::Neutral),
        CheckOutcome::Unknown => chip(copy::STACK_CI_UNKNOWN, BadgeTone::Neutral),
    }
}

fn ci_cell(summary: Option<&StackBranchSummary>) -> StackChip {
    match live_pull_request(summary).and_then(|request| request.ci_status.as_deref()) {
        Some(status) => ci_chip(status),
        None => StackChip { empty: true, ..chip(copy::STACK_CI_NONE, BadgeTone::Neutral) },
    }
}

fn linked_pull_request<'a>(
    node: &StackNode,
    rows: &'a [PullRequestRowView],
) -> Option<&'a PullRequestRowView> {
    rows.iter().filter(|row| row.is_open()).find(|row| {
        row.head.as_ref().is_some_and(|head| head.branch.as_ref() == Some(&node.branch_name))
            || node
                .provider_binding
                .as_ref()
                .is_some_and(|binding| binding.change_request_number == row.number)
    })
}

fn linked_ci(row: &PullRequestRowView) -> Option<StackChip> {
    let ci = row.detail.ci.as_ref()?;
    let CiCounts { passed, failed, cancelled, pending } = ci.counts?;
    Some(chip(copy::stack_ci_count(passed, failed, cancelled, pending), ci.tone))
}

fn aggregate_ci(rows: &[&PullRequestRowView]) -> Option<StackChip> {
    let tones: Vec<BadgeTone> =
        rows.iter().filter_map(|row| row.detail.ci.as_ref().map(|ci| ci.tone)).collect();
    if tones.is_empty() {
        return None;
    }
    Some(if tones.iter().any(|tone| matches!(tone, BadgeTone::Danger | BadgeTone::Critical)) {
        chip(copy::REVIEW_CHECK_FAILED, BadgeTone::Danger)
    } else if tones.contains(&BadgeTone::Warning) {
        chip(copy::REVIEW_CHECK_CANCELLED, BadgeTone::Warning)
    } else if tones.iter().all(|tone| matches!(tone, BadgeTone::Success)) {
        chip(copy::REVIEW_CHECK_PASSED, BadgeTone::Success)
    } else {
        chip(copy::REVIEW_CHECK_RUNNING, BadgeTone::Info)
    })
}

fn needs_restack(outcome: &StackNodeOutcome) -> bool {
    matches!(
        outcome,
        StackNodeOutcome::ParentMoved { .. }
            | StackNodeOutcome::ParentMovedAndTipMovedExternally { .. }
    )
}

fn out_of_sync(data: &StackPanelData) -> usize {
    data.reconciliations.iter().filter(|row| needs_restack(&row.outcome)).count()
}

fn sync_summary(data: &StackPanelData) -> Option<StackChip> {
    if data.reconciliations.is_empty() {
        return None;
    }
    let outcomes = || data.reconciliations.iter().map(|row| &row.outcome);
    Some(if out_of_sync(data) > 0 {
        chip(copy::STACK_OUTCOME_PARENT_MOVED, BadgeTone::Warning)
    } else if outcomes().any(|outcome| matches!(outcome, StackNodeOutcome::ParentMerged { .. })) {
        chip(copy::STACK_SYNC_BEHIND_MAIN, BadgeTone::Warning)
    } else if outcomes().all(|outcome| matches!(outcome, StackNodeOutcome::InSync)) {
        chip(copy::STACK_OUTCOME_IN_SYNC, BadgeTone::Success)
    } else {
        chip(copy::STACK_OUTCOME_UNKNOWN, BadgeTone::Neutral)
    })
}

fn sync_chip(outcome: Option<&StackNodeOutcome>) -> StackChip {
    chip(outcome_state_label(outcome), outcome_tone(outcome))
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
                .join(copy::LIST_SEPARATOR),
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

pub(super) fn is_join(stack: &Stack, branch: &str) -> bool {
    stack.edges.iter().any(|edge| edge.child_branch == branch && !edge.primary)
}

pub(super) fn join_gate(
    stack: &Stack,
    branch: &str,
    outcome: Option<&StackNodeOutcome>,
) -> Option<StackChip> {
    if !is_join(stack, branch) {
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

fn node_summary<'a>(data: &'a StackPanelData, branch_name: &str) -> Option<&'a StackBranchSummary> {
    data.summaries.iter().find(|summary| summary.branch_name == branch_name)
}

fn node_outcome<'a>(data: &'a StackPanelData, branch_name: &str) -> Option<&'a StackNodeOutcome> {
    data.reconciliations.iter().find(|row| row.branch_name == branch_name).map(|row| &row.outcome)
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
    stack_order(&nodes, &edges).into_iter().map(|index| kept[index]).collect()
}

fn node_index(stack: &Stack, branch: &str) -> Option<usize> {
    stack.nodes.iter().position(|node| node.branch_name == branch)
}

fn trunk_row(
    stack: &Stack,
    default_branch: Option<&str>,
    rail: RowRail,
    row: usize,
) -> StackTrunkRow {
    let color = crate::theme::branch_color_index(&stack.trunk_branch, default_branch);
    StackTrunkRow {
        branch: stack.trunk_branch.clone(),
        rail: DisplayRail::new(rail, row, std::rc::Rc::default()).with_node_color(color),
    }
}

fn walk_order(stack: &Stack) -> Vec<usize> {
    stack_order(&stack.nodes, &stack.edges)
}

fn tally(
    chips: impl Iterator<Item = (StackChip, Option<StackAction>)>,
) -> Vec<(StackChip, Option<StackAction>)> {
    let mut counts: Vec<(StackChip, usize, Option<StackAction>)> = Vec::new();
    for (chip, action) in chips {
        match counts.iter_mut().find(|(seen, _, _)| *seen == chip) {
            Some((_, count, _)) => *count += 1,
            None => counts.push((chip, 1, action)),
        }
    }
    counts
        .into_iter()
        .map(|(chip, count, action)| {
            let action = action.filter(|_| count == 1);
            let label = copy::stack_overview_count(count, &chip.label);
            (StackChip { label, tone: chip.tone, empty: false }, action)
        })
        .collect()
}

fn overview_groups(rows: &[StackTableRow]) -> Vec<StackOverviewGroup> {
    if rows.is_empty() {
        return Vec::new();
    }
    let group = |title, pick: fn(&StackTableRow) -> (&StackChip, Option<StackAction>)| {
        let picked = rows.iter().map(|row| {
            let (chip, action) = pick(row);
            (chip.clone(), action)
        });
        StackOverviewGroup { title, chips: tally(picked) }
    };
    vec![
        group(copy::STACK_COLUMN_PULL_REQUEST, |row| (&row.pull_request, row.show_pull_request)),
        group(copy::STACK_COLUMN_CI, |row| (&row.ci, None)),
        group(copy::STACK_COLUMN_SYNC, |row| (&row.sync, None)),
    ]
}

fn root_label(stack: &Stack) -> String {
    match walk_order(stack).last() {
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
        signatures: preview.signatures,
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
        leaving_branches: preview.leaving_branches.clone(),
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
    chips.extend(preview.signatures.sentence().map(|line| chip(line, BadgeTone::Warning)));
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
    chips.extend(
        preview
            .leaving_branches
            .iter()
            .map(|branch| chip(copy::stack_preview_leaving(branch), BadgeTone::Neutral)),
    );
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
            StackSubmissionAction::LeasePush { layer, .. } => {
                submission_in_scope(submission, &layer.branch_name)
            }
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
