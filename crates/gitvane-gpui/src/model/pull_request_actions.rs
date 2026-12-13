use shared_errors::{Error, Result};
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderMergeMethod, ProviderPullRequestAction, ProviderPullRequestActionReceipt,
    ProviderPullRequestActionRequest,
};

use crate::copy;
use crate::model::{
    ManagementConfirmation, PullRequestBarAction, PullRequestRowView, ReviewTarget,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestControl {
    Merge,
    Close,
    Reopen,
    MarkReady,
    Checkout,
    RerunChecks,
    Reviewers,
}

impl PullRequestControl {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => copy::PR_ACTION_MERGE,
            Self::Close => copy::PR_ACTION_CLOSE,
            Self::Reopen => copy::PR_ACTION_REOPEN,
            Self::MarkReady => copy::PR_ACTION_MARK_READY,
            Self::Checkout => copy::PR_ACTION_CHECKOUT,
            Self::RerunChecks => copy::PR_ACTION_RERUN_CHECKS,
            Self::Reviewers => copy::PR_ACTION_ADD_REVIEWER,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Close => "close",
            Self::Reopen => "reopen",
            Self::MarkReady => "mark-ready",
            Self::Checkout => "checkout",
            Self::RerunChecks => "rerun-checks",
            Self::Reviewers => "add-reviewer",
        }
    }

    pub fn bar_action(self) -> PullRequestBarAction {
        match self {
            Self::Merge => PullRequestBarAction::Merge(ProviderMergeMethod::Merge),
            Self::Close => PullRequestBarAction::Close,
            Self::Reopen => PullRequestBarAction::Reopen,
            Self::MarkReady => PullRequestBarAction::MarkReady,
            Self::Checkout => PullRequestBarAction::Checkout,
            Self::RerunChecks => PullRequestBarAction::RerunChecks,
            Self::Reviewers => PullRequestBarAction::AddReviewer,
        }
    }

    pub fn applies_to(self, row: &PullRequestRowView) -> bool {
        match self {
            Self::Merge | Self::Close | Self::Reviewers => row.is_open(),
            Self::Reopen => row.detail.state == Some(PrQueryState::Closed),
            Self::MarkReady => row.is_open() && row.detail.draft,
            Self::Checkout => row.is_open(),
            Self::RerunChecks => row.detail.failed_checks.is_some_and(|failed| failed > 0),
        }
    }
}

const REVIEWER_DRAFT_MAX_CHARS: usize = 64;

pub const MERGE_METHODS: [ProviderMergeMethod; 3] =
    [ProviderMergeMethod::Merge, ProviderMergeMethod::Squash, ProviderMergeMethod::Rebase];

pub fn merge_method_label(method: ProviderMergeMethod) -> &'static str {
    match method {
        ProviderMergeMethod::Merge => copy::PR_ACTION_METHOD_MERGE,
        ProviderMergeMethod::Squash => copy::PR_ACTION_METHOD_SQUASH,
        ProviderMergeMethod::Rebase => copy::PR_ACTION_METHOD_REBASE,
    }
}

pub fn merge_button_label(method: ProviderMergeMethod) -> &'static str {
    match method {
        ProviderMergeMethod::Merge => copy::PR_ACTION_MERGE,
        ProviderMergeMethod::Squash => copy::PR_ACTION_BUTTON_SQUASH,
        ProviderMergeMethod::Rebase => copy::PR_ACTION_BUTTON_REBASE,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingWrite {
    Merge(ProviderMergeMethod),
    Close,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestBarView {
    pub reviewer_draft: String,
    pub overflow_open: bool,
    pub merge_menu_open: bool,
    pub merge_method: ProviderMergeMethod,
    pub busy: bool,
    pub local_repository_open: bool,
    pub review_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckoutTarget {
    pub connection_id: String,
    pub number: u64,
    pub head_branch: Option<String>,
    pub expected_head: String,
}

#[derive(Debug, Clone)]
pub enum PullRequestCommand {
    Action(ProviderPullRequestActionRequest),
    Checkout(PullRequestCheckoutTarget),
}

impl PullRequestCommand {
    pub fn job_label(&self) -> &'static str {
        match self {
            Self::Action(request) => match request.action {
                ProviderPullRequestAction::Merge { .. } => copy::JOB_PR_MERGE,
                ProviderPullRequestAction::Close => copy::JOB_PR_CLOSE,
                ProviderPullRequestAction::Reopen => copy::JOB_PR_REOPEN,
                ProviderPullRequestAction::MarkReady => copy::JOB_PR_MARK_READY,
                ProviderPullRequestAction::RerunFailedChecks => copy::JOB_PR_RERUN_CHECKS,
                ProviderPullRequestAction::RerunJob { .. } => copy::JOB_PR_RERUN_JOB,
                ProviderPullRequestAction::RequestReviewers { .. } => copy::JOB_PR_REVIEWERS,
                ProviderPullRequestAction::RemoveReviewers { .. } => copy::JOB_PR_REVIEWERS_REMOVE,
                ProviderPullRequestAction::SetLabels { .. } => copy::JOB_PR_LABELS,
            },
            Self::Checkout(_) => copy::JOB_PR_CHECKOUT,
        }
    }

    pub fn failure_summary(&self) -> &'static str {
        match self {
            Self::Action(request) => match request.action {
                ProviderPullRequestAction::Merge { .. } => copy::PR_MERGE_FAILED,
                ProviderPullRequestAction::Close => copy::PR_CLOSE_FAILED,
                ProviderPullRequestAction::Reopen => copy::PR_REOPEN_FAILED,
                ProviderPullRequestAction::MarkReady => copy::PR_MARK_READY_FAILED,
                ProviderPullRequestAction::RerunFailedChecks => copy::PR_RERUN_CHECKS_FAILED,
                ProviderPullRequestAction::RerunJob { .. } => copy::PR_RERUN_JOB_FAILED,
                ProviderPullRequestAction::RequestReviewers { .. } => copy::PR_REVIEWERS_FAILED,
                ProviderPullRequestAction::RemoveReviewers { .. } => {
                    copy::PR_REVIEWERS_REMOVE_FAILED
                }
                ProviderPullRequestAction::SetLabels { .. } => copy::PR_LABELS_FAILED,
            },
            Self::Checkout(_) => copy::PR_CHECKOUT_FAILED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestCommandOutcome {
    Done,
    Uncertain(String),
}

impl From<ProviderPullRequestActionReceipt> for PullRequestCommandOutcome {
    fn from(receipt: ProviderPullRequestActionReceipt) -> Self {
        if receipt.confirmed { Self::Done } else { Self::Uncertain(receipt.detail) }
    }
}

#[derive(Debug, Clone)]
pub enum PullRequestBarEffect {
    None,
    OpenReview(ReviewTarget),
    OpenInBrowser(ReviewTarget),
    Copy(String),
    Run(PullRequestCommand),
    Refused(&'static str),
    Failed(Error),
}

fn write_block(row: &PullRequestRowView, bar: &PullRequestBarView) -> Option<&'static str> {
    if bar.busy {
        Some(copy::PR_ACTION_BUSY)
    } else if row.account_unavailable {
        Some(copy::PR_ACTION_ACCOUNT_UNAVAILABLE)
    } else if row.head.is_none() {
        Some(copy::PR_ACTION_NO_HEAD)
    } else {
        None
    }
}

pub fn control_block(
    control: PullRequestControl,
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
) -> Option<&'static str> {
    match control {
        PullRequestControl::Checkout => {
            if bar.busy {
                Some(copy::PR_ACTION_BUSY)
            } else if row.head.is_none() {
                Some(copy::PR_ACTION_NO_HEAD)
            } else if !bar.local_repository_open {
                Some(copy::PR_ACTION_NO_LOCAL_REPOSITORY)
            } else {
                None
            }
        }
        PullRequestControl::Merge => write_block(row, bar).or_else(|| {
            if !row.is_open() {
                Some(copy::PR_ACTION_NOT_OPEN)
            } else if row.detail.draft {
                Some(copy::PR_ACTION_DRAFT)
            } else if row.detail.failed_checks.is_some_and(|failed| failed > 0) {
                Some(copy::PR_ACTION_CHECKS_FAILING)
            } else if row.detail.checks_unknown {
                Some(copy::PR_ACTION_CHECKS_UNKNOWN)
            } else {
                None
            }
        }),
        PullRequestControl::Close => {
            write_block(row, bar).or_else(|| (!row.is_open()).then_some(copy::PR_ACTION_NOT_OPEN))
        }
        PullRequestControl::Reopen => write_block(row, bar).or_else(|| {
            (row.detail.state != Some(PrQueryState::Closed)).then_some(copy::PR_ACTION_NOT_CLOSED)
        }),
        PullRequestControl::MarkReady => write_block(row, bar).or_else(|| {
            if !row.is_open() {
                Some(copy::PR_ACTION_NOT_OPEN)
            } else if !row.detail.draft {
                Some(copy::PR_ACTION_NOT_DRAFT)
            } else {
                None
            }
        }),
        PullRequestControl::Reviewers => {
            write_block(row, bar).or_else(|| (!row.is_open()).then_some(copy::PR_ACTION_NOT_OPEN))
        }
        PullRequestControl::RerunChecks => write_block(row, bar).or_else(|| {
            (!row.detail.failed_checks.is_some_and(|failed| failed > 0))
                .then_some(copy::PR_ACTION_NO_FAILED_CHECKS)
        }),
    }
}

fn action_request(
    row: &PullRequestRowView,
    action: ProviderPullRequestAction,
) -> Result<PullRequestCommand> {
    let head = row
        .head
        .as_ref()
        .ok_or_else(|| Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() })?;
    Ok(PullRequestCommand::Action(ProviderPullRequestActionRequest {
        repository: ReviewTarget::from_row(row).repository()?,
        number: row.number,
        expected_head: head.oid.clone(),
        action,
    }))
}

fn checkout_command(row: &PullRequestRowView) -> Result<PullRequestCommand> {
    let head = row
        .head
        .as_ref()
        .ok_or_else(|| Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() })?;
    Ok(PullRequestCommand::Checkout(PullRequestCheckoutTarget {
        connection_id: row.connection_id.clone(),
        number: row.number,
        head_branch: Some(head.branch.clone()),
        expected_head: head.oid.clone(),
    }))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestBarState {
    overflow_open: bool,
    merge_menu_open: bool,
    merge_method: ProviderMergeMethod,
    pending: Option<PendingWrite>,
    reviewer_draft: String,
    busy: bool,
}

impl PullRequestBarState {
    pub fn view(&self, local_repository_open: bool) -> PullRequestBarView {
        PullRequestBarView {
            reviewer_draft: self.reviewer_draft.clone(),
            overflow_open: self.overflow_open,
            merge_menu_open: self.merge_menu_open,
            merge_method: self.merge_method,
            busy: self.busy,
            local_repository_open,
            review_open: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn finish(&mut self) {
        self.busy = false;
    }

    pub fn confirmation(&self, row: &PullRequestRowView) -> Option<ManagementConfirmation> {
        let pending = self.pending?;
        let subject = copy::pr_action_subject(&row.reference, &row.title);
        Some(match pending {
            PendingWrite::Merge(method) => ManagementConfirmation {
                title: copy::PR_CONFIRM_MERGE_TITLE,
                warning: copy::PR_CONFIRM_MERGE_WARNING,
                confirm: merge_method_label(method),
                subject,
            },
            PendingWrite::Close => ManagementConfirmation {
                title: copy::PR_CONFIRM_CLOSE_TITLE,
                warning: copy::PR_CONFIRM_CLOSE_WARNING,
                confirm: copy::PR_ACTION_CLOSE,
                subject,
            },
        })
    }

    pub fn apply(
        &mut self,
        action: PullRequestBarAction,
        row: &PullRequestRowView,
        local_repository_open: bool,
    ) -> PullRequestBarEffect {
        let view = self.view(local_repository_open);
        match action {
            PullRequestBarAction::OpenReview => {
                PullRequestBarEffect::OpenReview(ReviewTarget::from_row(row))
            }
            PullRequestBarAction::OpenInBrowser => {
                self.overflow_open = false;
                PullRequestBarEffect::OpenInBrowser(ReviewTarget::from_row(row))
            }
            PullRequestBarAction::TakeOffline => {
                self.overflow_open = false;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::SetOverflow(open) => {
                self.overflow_open = open;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::SetMergeMenu(open) => {
                self.merge_menu_open = open;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::Copy(text) => {
                self.overflow_open = false;
                PullRequestBarEffect::Copy(text)
            }
            PullRequestBarAction::Cancel => {
                self.pending = None;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::Merge(method) => {
                self.merge_menu_open = false;
                self.merge_method = method;
                self.stage(PullRequestControl::Merge, PendingWrite::Merge(method), row, &view)
            }
            PullRequestBarAction::Close => {
                self.stage(PullRequestControl::Close, PendingWrite::Close, row, &view)
            }
            PullRequestBarAction::EditReviewerDraft(text) => {
                self.reviewer_draft = text.chars().take(REVIEWER_DRAFT_MAX_CHARS).collect();
                PullRequestBarEffect::None
            }
            PullRequestBarAction::AddReviewer => {
                let login = self.reviewer_draft.trim().to_owned();
                if login.is_empty() {
                    return PullRequestBarEffect::Refused(copy::PR_REVIEWER_EMPTY);
                }
                let effect = self.run(
                    PullRequestControl::Reviewers,
                    row,
                    &view,
                    action_request(
                        row,
                        ProviderPullRequestAction::RequestReviewers { reviewers: vec![login] },
                    ),
                );
                if matches!(effect, PullRequestBarEffect::Run(_)) {
                    self.reviewer_draft.clear();
                }
                effect
            }
            PullRequestBarAction::RemoveReviewer(login) => self.run(
                PullRequestControl::Reviewers,
                row,
                &view,
                action_request(
                    row,
                    ProviderPullRequestAction::RemoveReviewers { reviewers: vec![login] },
                ),
            ),
            PullRequestBarAction::Confirm => match self.pending.take() {
                Some(pending) => self.run_pending(pending, row, &view),
                None => PullRequestBarEffect::None,
            },
            PullRequestBarAction::Reopen => self.run(
                PullRequestControl::Reopen,
                row,
                &view,
                action_request(row, ProviderPullRequestAction::Reopen),
            ),
            PullRequestBarAction::MarkReady => self.run(
                PullRequestControl::MarkReady,
                row,
                &view,
                action_request(row, ProviderPullRequestAction::MarkReady),
            ),
            PullRequestBarAction::RerunChecks => self.run(
                PullRequestControl::RerunChecks,
                row,
                &view,
                action_request(row, ProviderPullRequestAction::RerunFailedChecks),
            ),
            PullRequestBarAction::Checkout => {
                self.overflow_open = false;
                self.run(PullRequestControl::Checkout, row, &view, checkout_command(row))
            }
        }
    }

    fn stage(
        &mut self,
        control: PullRequestControl,
        pending: PendingWrite,
        row: &PullRequestRowView,
        view: &PullRequestBarView,
    ) -> PullRequestBarEffect {
        match control_block(control, row, view) {
            Some(reason) => PullRequestBarEffect::Refused(reason),
            None => {
                self.pending = Some(pending);
                PullRequestBarEffect::None
            }
        }
    }

    fn run_pending(
        &mut self,
        pending: PendingWrite,
        row: &PullRequestRowView,
        view: &PullRequestBarView,
    ) -> PullRequestBarEffect {
        let (control, action) = match pending {
            PendingWrite::Merge(method) => {
                (PullRequestControl::Merge, ProviderPullRequestAction::Merge { method })
            }
            PendingWrite::Close => (PullRequestControl::Close, ProviderPullRequestAction::Close),
        };
        self.run(control, row, view, action_request(row, action))
    }

    fn run(
        &mut self,
        control: PullRequestControl,
        row: &PullRequestRowView,
        view: &PullRequestBarView,
        command: Result<PullRequestCommand>,
    ) -> PullRequestBarEffect {
        match control_block(control, row, view) {
            Some(reason) => PullRequestBarEffect::Refused(reason),
            None => match command {
                Ok(command) => {
                    self.busy = true;
                    PullRequestBarEffect::Run(command)
                }
                Err(error) => PullRequestBarEffect::Failed(error),
            },
        }
    }
}
