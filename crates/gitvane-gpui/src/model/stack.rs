use gitvane_core::stack_panel::StackPanelData;
use shared_types::{
    PrQueryState, PrReviewDecision, Stack, StackBranchSummary, StackBranchUnavailable, StackId,
    StackNodeOutcome, StackNodePreviewVerdict, StackOperation, StackOperationKind,
    StackOperationState, StackPauseReason, StackPreview, StackRestorePoint,
    StackRestorePointRefusal, StackRestorePointStatus,
};
use workspace_runtime::graph_rows::RowRail;

use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::{LoadGate, ManagementConfirmation, short_oid, stack_rails};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackAction {
    Refresh,
    Select(usize),
    Preview,
    Apply,
    DiscardPreview,
    Continue(usize),
    Skip(usize),
    Abort(usize),
    Restore(usize),
    Adopt(usize),
    OpenRename,
    OpenCreate,
    CloseForm,
    Rename,
    Create,
    Checkout(usize),
    ToggleCommits(usize),
    History(usize),
    HistoryCommit(usize, usize),
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackField {
    Name,
    Trunk,
    Initial,
}

const FIELD_COUNT: usize = 3;
const RENAME_FIELDS: &[StackField] = &[StackField::Name];
const CREATE_FIELDS: &[StackField] = &[StackField::Name, StackField::Trunk, StackField::Initial];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackFormKind {
    Create,
    Rename,
}

impl StackFormKind {
    pub fn fields(self) -> &'static [StackField] {
        match self {
            Self::Create => CREATE_FIELDS,
            Self::Rename => RENAME_FIELDS,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Create => copy::STACK_ACTION_CREATE,
            Self::Rename => copy::STACK_ACTION_RENAME,
        }
    }

    pub fn submit_label(self) -> &'static str {
        match self {
            Self::Create => copy::STACK_ACTION_CREATE,
            Self::Rename => copy::STACK_FORM_SAVE_NAME,
        }
    }

    pub fn submit(self) -> StackAction {
        match self {
            Self::Create => StackAction::Create,
            Self::Rename => StackAction::Rename,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OpenForm {
    Create,
    Rename(StackId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackPlan {
    Preview(Stack),
    Apply(Stack, Box<StackPreview>),
    Continue { operation_id: String, branch_name: String },
    Skip { operation_id: String, branch_name: String },
    Abort(String),
    Restore(String),
    Adopt(String),
    Rename(Stack, String),
    Create { name: String, trunk_branch: String, initial_branch: String },
    Checkout(String),
}

impl StackPlan {
    pub fn closes_form(&self) -> bool {
        matches!(self, Self::Rename(..) | Self::Create { .. })
    }

    pub fn job(&self) -> &'static str {
        match self {
            Self::Preview(_) => copy::JOB_PREVIEWING_RESTACK,
            Self::Apply(..) => copy::JOB_APPLYING_RESTACK,
            Self::Continue { .. } => copy::JOB_CONTINUING_RESTACK,
            Self::Skip { .. } => copy::JOB_SKIPPING_RESTACK,
            Self::Abort(_) => copy::JOB_ABORTING_RESTACK,
            Self::Restore(_) => copy::JOB_RESTORING_STACK,
            Self::Adopt(_) => copy::JOB_ADOPTING_STACK,
            Self::Rename(..) => copy::JOB_RENAMING_STACK,
            Self::Create { .. } => copy::JOB_CREATING_STACK,
            Self::Checkout(_) => copy::JOB_CHECKING_OUT_STACK_BRANCH,
        }
    }

    pub fn failure(&self) -> &'static str {
        match self {
            Self::Preview(_) => copy::STACK_PREVIEW_FAILED,
            Self::Apply(..) => copy::STACK_APPLY_FAILED,
            Self::Continue { .. } => copy::STACK_CONTINUE_FAILED,
            Self::Skip { .. } => copy::STACK_SKIP_FAILED,
            Self::Abort(_) => copy::STACK_ABORT_FAILED,
            Self::Restore(_) => copy::STACK_RESTORE_FAILED,
            Self::Adopt(_) => copy::STACK_ADOPT_FAILED,
            Self::Rename(..) => copy::STACK_RENAME_FAILED,
            Self::Create { .. } => copy::STACK_CREATE_FAILED,
            Self::Checkout(_) => copy::STACK_CHECKOUT_FAILED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackOutcome {
    Previewed(Box<StackPreview>),
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackRefusal {
    NoSelection,
    NoPreview,
    Rename,
    Create,
    NoPause,
    UnknownRow,
}

impl StackRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::NoSelection => copy::STACK_REFUSAL_NO_SELECTION,
            Self::NoPreview => copy::STACK_REFUSAL_NO_PREVIEW,
            Self::Rename => copy::STACK_REFUSAL_RENAME,
            Self::Create => copy::STACK_REFUSAL_CREATE,
            Self::NoPause => copy::STACK_REFUSAL_NO_PAUSE,
            Self::UnknownRow => copy::STACK_REFUSAL_UNKNOWN_ROW,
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
pub struct StackCard {
    pub name: String,
    pub trunk: String,
    pub branches: String,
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
    pub detail: String,
    pub chips: Vec<StackChip>,
    pub actions: Vec<(StackAction, &'static str)>,
    pub rail: RowRail,
    pub commits: Vec<StackCommitLine>,
    pub more_commits: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackSections {
    pub heading: String,
    pub stacks: Vec<StackCard>,
    pub branches: Vec<StackBranchRow>,
    pub preview: Vec<StackEntry>,
    pub operations: Vec<StackEntry>,
    pub candidates: Vec<StackEntry>,
    pub rejected: Vec<StackEntry>,
    pub restore_points: Vec<StackEntry>,
    pub can_preview: bool,
    pub can_apply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackBody {
    Loading,
    Empty,
    Notice(&'static str),
    Sections(Box<StackSections>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Apply(Box<Stack>, Box<StackPreview>),
    Abort(String),
    Restore(String, String),
}

#[derive(Debug, Default)]
pub struct StackModel {
    loading: bool,
    data: Option<StackPanelData>,
    preview: Option<StackPreview>,
    drafts: [String; FIELD_COUNT],
    form: Option<OpenForm>,
    pending: Option<Pending>,
    expanded: Vec<String>,
    gate: LoadGate,
}

fn stack_title(stack: &Stack) -> String {
    match &stack.display_name {
        Some(name) => name.clone(),
        None => copy::STACK_UNNAMED.to_owned(),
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

fn review_label(decision: PrReviewDecision) -> &'static str {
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

fn pause_reason_label(reason: StackPauseReason) -> &'static str {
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
        Some(
            StackNodeOutcome::ParentMoved { .. }
            | StackNodeOutcome::TipMovedExternally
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

fn review_tone(decision: PrReviewDecision) -> BadgeTone {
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
    summary: Option<&StackBranchSummary>,
    outcome: Option<&StackNodeOutcome>,
) -> Vec<StackChip> {
    let state = match outcome {
        Some(outcome) => outcome_label(outcome),
        None => copy::STACK_OUTCOME_UNKNOWN,
    };
    let mut chips = vec![chip(state, outcome_tone(outcome))];
    if let Some(request) = summary.and_then(|summary| summary.pull_request.as_ref()) {
        chips.push(chip(pull_request_label(&request.state), pull_request_tone(&request.state)));
        chips.extend(
            request
                .review_decision
                .map(|decision| chip(review_label(decision), review_tone(decision))),
        );
        chips.extend(request.ci_status.clone().map(|status| chip(status, BadgeTone::Neutral)));
        if request.stale {
            chips.push(chip(copy::STACK_PR_STALE, BadgeTone::Warning));
        }
    }
    chips
}

fn branch_detail(summary: Option<&StackBranchSummary>) -> String {
    let Some(summary) = summary else {
        return String::new();
    };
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
    joined(parts)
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

fn restore_label(data: &StackPanelData, point: &StackRestorePoint) -> String {
    let named = point
        .stack_id
        .as_ref()
        .and_then(|id| data.listing.stacks.iter().find(|stack| stack.id == *id));
    let name = match (named, point.branches.first()) {
        (Some(stack), _) => stack_title(stack),
        (None, Some(branch)) => copy::stack_restore_missing_stack(&branch.branch_name),
        (None, None) => copy::STACK_RESTORE_UNKNOWN_STACK.to_owned(),
    };
    copy::stack_restore_label(&name)
}

fn restore_written(unix_ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(unix_ms).map(|at| {
        at.with_timezone(&chrono::Local).format(copy::STACK_RESTORE_TIME_FORMAT).to_string()
    })
}

fn restore_entry(index: usize, data: &StackPanelData, point: &StackRestorePoint) -> StackEntry {
    let mut parts = vec![copy::stack_branch_count(point.branches.len())];
    parts.extend(point.written_at_unix_ms.and_then(restore_written));
    let mut actions = Vec::new();
    match &point.status {
        StackRestorePointStatus::Restorable => {
            actions.push((StackAction::Restore(index), copy::STACK_ACTION_RESTORE));
        }
        StackRestorePointStatus::Refused { reason } => {
            parts.push(restore_refusal_label(*reason).to_owned());
        }
    }
    StackEntry { label: restore_label(data, point), detail: joined(parts), actions }
}

fn operation_entry(index: usize, operation: &StackOperation) -> StackEntry {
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
        StackOperationState::Failed { detail } => parts.push(detail.clone()),
        StackOperationState::Planned | StackOperationState::Running => {
            actions.push((StackAction::Abort(index), copy::STACK_ACTION_ABORT));
        }
        StackOperationState::Completed | StackOperationState::Aborted => {}
    }
    StackEntry {
        label: operation_kind_label(operation.kind).to_owned(),
        detail: joined(parts),
        actions,
    }
}

fn first_paused_branch(operation: &StackOperation) -> Option<String> {
    match &operation.state {
        StackOperationState::Paused { pauses } => {
            pauses.first().map(|pause| pause.branch_name.clone())
        }
        _ => None,
    }
}

impl StackModel {
    pub fn close(&mut self) {
        self.expanded.clear();
        self.preview = None;
        self.pending = None;
        self.gate.begin();
    }

    pub fn begin_load(&mut self) -> u64 {
        self.loading = true;
        self.gate.begin()
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn set_data(&mut self, data: StackPanelData) {
        self.loading = false;
        let selected_id = data.selected.as_ref().map(|stack| stack.id.as_str().to_owned());
        let selected = selected_id.as_deref();
        if self.preview.as_ref().is_some_and(|preview| selected != Some(preview.stack_id.as_str()))
        {
            self.preview = None;
        }
        self.data = Some(data);
        let stale = matches!(
            &self.form,
            Some(OpenForm::Rename(id)) if selected_id.as_deref() != Some(id.as_str())
        );
        if stale {
            self.close_form();
        }
    }

    pub fn finish_failed_load(&mut self) {
        self.loading = false;
    }

    pub fn selected_id(&self) -> Option<String> {
        let selected = self.data.as_ref()?.selected.as_ref()?;
        Some(selected.id.as_str().to_owned())
    }

    pub fn draft(&self, field: StackField) -> &str {
        &self.drafts[field as usize]
    }

    pub fn set_draft(&mut self, field: StackField, draft: String) {
        self.drafts[field as usize] = draft;
    }

    pub fn form(&self) -> Option<StackFormKind> {
        self.form.as_ref().map(|open| match open {
            OpenForm::Create => StackFormKind::Create,
            OpenForm::Rename(_) => StackFormKind::Rename,
        })
    }

    pub fn form_subject(&self) -> Option<String> {
        let OpenForm::Rename(id) = self.form.as_ref()? else {
            return None;
        };
        let stack = self.data.as_ref()?.listing.stacks.iter().find(|stack| stack.id == *id)?;
        Some(stack_title(stack))
    }

    pub fn open_create(&mut self) {
        self.drafts = Default::default();
        self.form = Some(OpenForm::Create);
    }

    pub fn open_rename(&mut self) -> Result<(), StackRefusal> {
        let stack = self.selected()?;
        let id = stack.id.clone();
        let draft: String = stack.display_name.iter().cloned().collect();
        self.drafts = Default::default();
        self.drafts[StackField::Name as usize] = draft;
        self.form = Some(OpenForm::Rename(id));
        Ok(())
    }

    pub fn close_form(&mut self) {
        self.drafts = Default::default();
        self.form = None;
    }

    pub fn can_rename(&self) -> bool {
        self.selected().is_ok()
    }

    pub fn set_preview(&mut self, preview: StackPreview) {
        self.preview = Some(preview);
    }

    pub fn clear_preview(&mut self) {
        self.preview = None;
    }

    pub fn body(&self) -> StackBody {
        let Some(data) = &self.data else {
            return if self.loading {
                StackBody::Loading
            } else {
                StackBody::Notice(copy::STACK_UNAVAILABLE)
            };
        };
        if matches!(
            data.listing.discovery_state,
            shared_types::StackDiscoveryState::RepositoryUnavailable
        ) {
            return StackBody::Notice(copy::STACK_UNAVAILABLE);
        }
        let mut sections = StackSections {
            stacks: self.stack_entries(data),
            operations: data
                .operations
                .iter()
                .enumerate()
                .map(|(index, operation)| operation_entry(index, operation))
                .collect(),
            candidates: data
                .listing
                .candidates
                .iter()
                .enumerate()
                .map(|(index, candidate)| StackEntry {
                    label: copy::stack_candidate_label(
                        &stack_title(&candidate.stack),
                        candidate.stack.nodes.len(),
                    ),
                    detail: candidate.stack.trunk_branch.clone(),
                    actions: vec![(StackAction::Adopt(index), copy::STACK_ACTION_ADOPT)],
                })
                .collect(),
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
            restore_points: data
                .restore_points
                .iter()
                .enumerate()
                .map(|(index, point)| restore_entry(index, data, point))
                .collect(),
            ..StackSections::default()
        };
        if let Some(selected) = &data.selected {
            sections.heading = stack_title(selected);
            sections.branches = self.branch_entries(data, selected);
            sections.can_preview = !selected.nodes.is_empty();
            sections.can_apply = self.preview.is_some();
        }
        if let Some(preview) = &self.preview {
            sections.preview = preview
                .nodes
                .iter()
                .map(|node| StackEntry {
                    label: node.branch_name.clone(),
                    detail: verdict_label(node.verdict).to_owned(),
                    actions: Vec::new(),
                })
                .collect();
        }
        let empty = sections.stacks.is_empty()
            && sections.candidates.is_empty()
            && sections.rejected.is_empty()
            && sections.operations.is_empty()
            && sections.restore_points.is_empty();
        if empty {
            return StackBody::Empty;
        }
        StackBody::Sections(Box::new(sections))
    }

    fn stack_entries(&self, data: &StackPanelData) -> Vec<StackCard> {
        let selected = data.selected.as_ref().map(|stack| stack.id.as_str());
        data.listing
            .stacks
            .iter()
            .enumerate()
            .map(|(index, stack)| StackCard {
                name: stack_title(stack),
                trunk: format!("{} {}", copy::STACK_TRUNK, stack.trunk_branch),
                branches: copy::stack_branch_count(stack.nodes.len()),
                selected: selected == Some(stack.id.as_str()),
                action: StackAction::Select(index),
            })
            .collect()
    }

    fn branch_entries(&self, data: &StackPanelData, selected: &Stack) -> Vec<StackBranchRow> {
        stack_rails(selected)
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
                let checked_out = summary.is_some_and(|summary| summary.checked_out);
                let locatable = summary.is_some_and(|summary| {
                    summary.tip_oid.is_some() && summary.unavailable.is_none()
                });
                let listed = summary.is_some_and(|summary| !summary.commits.is_empty());
                let expanded = self.expanded.contains(&node.branch_name);
                let mut actions = Vec::new();
                if !checked_out {
                    actions.push((StackAction::Checkout(index), copy::STACK_ACTION_CHECKOUT));
                }
                if locatable {
                    actions.push((StackAction::History(index), copy::STACK_ACTION_HISTORY));
                }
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
                StackBranchRow {
                    label: node.branch_name.clone(),
                    detail: branch_detail(summary),
                    chips: branch_chips(summary, outcome),
                    actions,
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
        match self.expanded.iter().position(|open| *open == name) {
            Some(position) => {
                self.expanded.remove(position);
            }
            None => self.expanded.push(name),
        }
        Ok(())
    }

    pub fn history_oid(&self, index: usize, commit: Option<usize>) -> Result<String, StackRefusal> {
        let name = &self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)?.branch_name;
        let summary = self
            .data
            .as_ref()
            .and_then(|data| data.summaries.iter().find(|summary| &summary.branch_name == name))
            .ok_or(StackRefusal::UnknownRow)?;
        match commit {
            Some(position) => summary
                .commits
                .get(position)
                .map(|commit| commit.oid.clone())
                .ok_or(StackRefusal::UnknownRow),
            None => summary.tip_oid.clone().ok_or(StackRefusal::UnknownRow),
        }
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
            .and_then(|data| data.operations.get(index))
            .ok_or(StackRefusal::UnknownRow)
    }

    pub fn confirmation(&self) -> Option<ManagementConfirmation> {
        match self.pending.as_ref()? {
            Pending::Apply(stack, _) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_APPLY_TITLE,
                warning: copy::STACK_CONFIRM_APPLY_WARNING,
                confirm: copy::STACK_ACTION_APPLY,
                subject: stack_title(stack),
            }),
            Pending::Abort(id) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_ABORT_TITLE,
                warning: copy::STACK_CONFIRM_ABORT_WARNING,
                confirm: copy::STACK_ACTION_ABORT,
                subject: id.clone(),
            }),
            Pending::Restore(_, label) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_RESTORE_TITLE,
                warning: copy::STACK_CONFIRM_RESTORE_WARNING,
                confirm: copy::STACK_ACTION_RESTORE,
                subject: label.clone(),
            }),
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
        }
    }

    pub fn request_apply(&mut self) -> Result<(), StackRefusal> {
        let preview = self.preview.clone().ok_or(StackRefusal::NoPreview)?;
        let stack = self.selected()?.clone();
        self.pending = Some(Pending::Apply(Box::new(stack), Box::new(preview)));
        Ok(())
    }

    pub fn request_abort(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self.operation(index)?.id.as_str().to_owned();
        self.pending = Some(Pending::Abort(id));
        Ok(())
    }

    pub fn request_restore(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let point = data.restore_points.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pending = Some(Pending::Restore(
            point.operation_id.as_str().to_owned(),
            restore_label(data, point),
        ));
        Ok(())
    }

    pub fn preview_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::Preview(self.selected()?.clone()))
    }

    pub fn continue_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        let branch_name = first_paused_branch(operation).ok_or(StackRefusal::NoPause)?;
        Ok(StackPlan::Continue { operation_id: operation.id.as_str().to_owned(), branch_name })
    }

    pub fn skip_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        let branch_name = first_paused_branch(operation).ok_or(StackRefusal::NoPause)?;
        Ok(StackPlan::Skip { operation_id: operation.id.as_str().to_owned(), branch_name })
    }

    pub fn adopt_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let candidate = self
            .data
            .as_ref()
            .and_then(|data| data.listing.candidates.get(index))
            .ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::Adopt(candidate.stack.id.as_str().to_owned()))
    }

    pub fn checkout_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let node = self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::Checkout(node.branch_name.clone()))
    }

    fn required(&self, field: StackField, refusal: StackRefusal) -> Result<String, StackRefusal> {
        let value = self.draft(field).trim();
        if value.is_empty() {
            return Err(refusal);
        }
        Ok(value.to_owned())
    }

    pub fn rename_plan(&self) -> Result<StackPlan, StackRefusal> {
        let Some(OpenForm::Rename(id)) = &self.form else {
            return Err(StackRefusal::NoSelection);
        };
        let stack = self
            .data
            .as_ref()
            .and_then(|data| data.listing.stacks.iter().find(|stack| stack.id == *id))
            .ok_or(StackRefusal::UnknownRow)?
            .clone();
        Ok(StackPlan::Rename(stack, self.required(StackField::Name, StackRefusal::Rename)?))
    }

    pub fn create_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::Create {
            name: self.required(StackField::Name, StackRefusal::Create)?,
            trunk_branch: self.required(StackField::Trunk, StackRefusal::Create)?,
            initial_branch: self.required(StackField::Initial, StackRefusal::Create)?,
        })
    }
}
