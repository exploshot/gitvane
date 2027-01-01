use std::collections::{HashMap, HashSet};
use std::mem::{Discriminant, discriminant};
use texts::errors::shown;

use shared_errors::{Error, Result};
use shared_types::WorkspaceReview;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderIssueCommentRequest, ProviderKind, ProviderMergeMethod, ProviderMergeMode,
    ProviderMergeOptions, ProviderPullRequestAction, ProviderPullRequestActionReceipt,
    ProviderPullRequestActionRequest, ProviderRepository, ProviderReviewSubmit,
    ProviderReviewerCandidate,
};

use super::review_actions::{approval_rejects_body, offered_verdicts};
use crate::copy;
use crate::model::{
    LabelView, ManagementConfirmation, PendingRow, PlanSeed, PullRequestBarAction,
    PullRequestRowView, REVIEWER_QUERY_MIN_CHARS, ReviewForm, ReviewTarget, ReviewVerdict,
    ReviewerPool, ReviewerSuggestion, accepted_reviewer, rank_reviewer_suggestions, verdict_block,
};

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PullRequestControl {
        Merge => (copy::PR_ACTION_MERGE.as_str(), "merge", PullRequestBarAction::Merge(ProviderMergeMethod::Merge)),
        Close => (copy::PR_ACTION_CLOSE.as_str(), "close", PullRequestBarAction::Close),
        Reopen => (copy::PR_ACTION_REOPEN.as_str(), "reopen", PullRequestBarAction::Reopen),
        MarkReady => (copy::PR_ACTION_MARK_READY.as_str(), "mark-ready", PullRequestBarAction::MarkReady),
        ConvertToDraft => (copy::PR_ACTION_CONVERT_TO_DRAFT.as_str(), "convert-to-draft", PullRequestBarAction::ConvertToDraft),
        Checkout => (copy::PR_ACTION_CHECKOUT.as_str(), "checkout", PullRequestBarAction::Checkout),
        RerunChecks => (copy::PR_ACTION_RERUN_CHECKS.as_str(), "rerun-checks", PullRequestBarAction::RerunChecks),
        Reviewers => (copy::PR_ACTION_ADD_REVIEWER.as_str(), "add-reviewer", PullRequestBarAction::AddReviewer),
        Labels => (copy::PR_ACTION_ADD_LABEL.as_str(), "add-label", PullRequestBarAction::AddLabel),
        Review => (copy::REVIEW_BUTTON.as_str(), "review", PullRequestBarAction::OpenReview),
    }
    label: &'static str = 0;
    slug: &'static str = 1;
    bar_action: PullRequestBarAction = 2;
}

impl PullRequestControl {
    pub fn applies_to(self, row: &PullRequestRowView) -> bool {
        match self {
            Self::Merge | Self::Close | Self::Reviewers | Self::Labels => row.is_open(),
            Self::Reopen => row.detail.state == Some(PrQueryState::Closed),
            Self::MarkReady => row.is_open() && row.detail.draft,
            Self::ConvertToDraft => row.is_open() && !row.detail.draft,
            Self::Checkout => row.is_open(),
            Self::Review => row.is_open(),
            Self::RerunChecks => row.detail.unsuccessful_checks.is_some_and(|count| count > 0),
        }
    }
}

pub const MERGE_METHODS: [ProviderMergeMethod; 3] =
    [ProviderMergeMethod::Merge, ProviderMergeMethod::Squash, ProviderMergeMethod::Rebase];

pub fn merge_method_label(method: ProviderMergeMethod) -> ::texts::Text {
    match method {
        ProviderMergeMethod::Merge => copy::PR_ACTION_METHOD_MERGE,
        ProviderMergeMethod::Squash => copy::PR_ACTION_METHOD_SQUASH,
        ProviderMergeMethod::Rebase => copy::PR_ACTION_METHOD_REBASE,
    }
}

pub fn merge_button_label(method: ProviderMergeMethod) -> ::texts::Text {
    match method {
        ProviderMergeMethod::Merge => copy::PR_ACTION_MERGE,
        ProviderMergeMethod::Squash => copy::PR_ACTION_BUTTON_SQUASH,
        ProviderMergeMethod::Rebase => copy::PR_ACTION_BUTTON_REBASE,
    }
}

fn admin_merge_label(method: ProviderMergeMethod) -> ::texts::Text {
    match method {
        ProviderMergeMethod::Merge => copy::PR_ADMIN_MERGE,
        ProviderMergeMethod::Squash => copy::PR_ADMIN_MERGE_SQUASH,
        ProviderMergeMethod::Rebase => copy::PR_ADMIN_MERGE_REBASE,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingWrite {
    Merge(ProviderMergeMethod),
    AdminMerge(ProviderMergeMethod),
    Close,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MergeGate {
    #[default]
    Open,
    Blocked(&'static str),
}

impl MergeGate {
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Open => None,
            Self::Blocked(reason) => Some(reason),
        }
    }
}

#[derive(Debug)]
pub enum ReviewerSearchOutcome {
    Superseded,
    Settled,
    Resolved(String),
    Failed { error: Option<Error>, queued_dropped: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestBarView {
    pub mode: ProviderMergeMode,
    pub allowed: [bool; 3],
    pub admin_direct: bool,
    pub provider: Option<ProviderKind>,
    pub fast_forward: bool,
    pub read_only: bool,
    pub merge_gate: MergeGate,
    pub reviewer_draft: String,
    pub label_draft: String,
    pub comment_draft: String,
    pub reviewer_suggestions: Vec<ReviewerSuggestion>,
    pub overflow_open: bool,
    pub merge_menu_open: bool,
    pub merge_method: ProviderMergeMethod,
    pub busy: bool,
    pub local_repository_open: bool,
    pub review_open: bool,
    pub verdict: ReviewForm,
}

#[derive(Debug, Clone)]
pub struct PullRequestCheckoutTarget {
    pub repository: ProviderRepository,
    pub number: u64,
    pub expected_head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommentDraftKey {
    connection_id: String,
    repository_remote_id: String,
    number: u64,
}

impl CommentDraftKey {
    pub fn of(row: &PullRequestRowView) -> Self {
        Self {
            connection_id: row.connection_id.clone(),
            repository_remote_id: row.repository_remote_id.clone(),
            number: row.number,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedComment {
    pub key: CommentDraftKey,
    pub body: String,
}

#[derive(Debug, Clone)]
pub enum PullRequestCommand {
    Action(ProviderPullRequestActionRequest),
    Checkout(PullRequestCheckoutTarget),
    Review(Box<ReviewCommand>),
    Comment { draft_key: CommentDraftKey, request: ProviderIssueCommentRequest },
}

#[derive(Debug, Clone)]
pub struct ReviewCommand {
    pub submit: ProviderReviewSubmit,
    pub verdict: ReviewVerdict,
    pub review: WorkspaceReview,
    pub shown_drafts: Vec<PendingRow>,
}

impl PullRequestCommand {
    pub fn posted_comment(&self) -> Option<PostedComment> {
        match self {
            Self::Comment { draft_key, request } => {
                Some(PostedComment { key: draft_key.clone(), body: request.body.clone() })
            }
            Self::Action(_) | Self::Checkout(_) | Self::Review(_) => None,
        }
    }

    pub fn job_label(&self) -> ::texts::Text {
        match self {
            Self::Action(request) => match request.action {
                ProviderPullRequestAction::EnableAutoMerge { .. }
                | ProviderPullRequestAction::DisableAutoMerge
                | ProviderPullRequestAction::Enqueue
                | ProviderPullRequestAction::Dequeue => copy::PR_SCHEDULE_JOB,
                ProviderPullRequestAction::Merge { .. } => copy::JOB_PR_MERGE,
                ProviderPullRequestAction::Close => copy::JOB_PR_CLOSE,
                ProviderPullRequestAction::Reopen => copy::JOB_PR_REOPEN,
                ProviderPullRequestAction::MarkReady => copy::JOB_PR_MARK_READY,
                ProviderPullRequestAction::ConvertToDraft => copy::JOB_PR_CONVERT_TO_DRAFT,
                ProviderPullRequestAction::RerunFailedChecks => copy::JOB_PR_RERUN_CHECKS,
                ProviderPullRequestAction::RerunJob { .. } => copy::JOB_PR_RERUN_JOB,
                ProviderPullRequestAction::RequestReviewers { .. } => copy::JOB_PR_REVIEWERS,
                ProviderPullRequestAction::RemoveReviewers { .. } => copy::JOB_PR_REVIEWERS_REMOVE,
                ProviderPullRequestAction::SetLabels { .. } => copy::JOB_PR_LABELS,
                ProviderPullRequestAction::SetText { .. } => copy::JOB_PR_TEXT,
            },
            Self::Checkout(_) => copy::JOB_PR_CHECKOUT,
            Self::Review(_) => copy::JOB_SUBMITTING_REVIEW,
            Self::Comment { .. } => copy::JOB_PR_COMMENT,
        }
    }

    pub fn failure_summary(&self) -> ::texts::Text {
        match self {
            Self::Action(request) => match request.action {
                ProviderPullRequestAction::EnableAutoMerge { .. }
                | ProviderPullRequestAction::DisableAutoMerge
                | ProviderPullRequestAction::Enqueue
                | ProviderPullRequestAction::Dequeue => copy::PR_SCHEDULE_FAILED,
                ProviderPullRequestAction::Merge { .. } => copy::PR_MERGE_FAILED,
                ProviderPullRequestAction::Close => copy::PR_CLOSE_FAILED,
                ProviderPullRequestAction::Reopen => copy::PR_REOPEN_FAILED,
                ProviderPullRequestAction::MarkReady => copy::PR_MARK_READY_FAILED,
                ProviderPullRequestAction::ConvertToDraft => copy::PR_CONVERT_TO_DRAFT_FAILED,
                ProviderPullRequestAction::RerunFailedChecks => copy::PR_RERUN_CHECKS_FAILED,
                ProviderPullRequestAction::RerunJob { .. } => copy::PR_RERUN_JOB_FAILED,
                ProviderPullRequestAction::RequestReviewers { .. } => copy::PR_REVIEWERS_FAILED,
                ProviderPullRequestAction::RemoveReviewers { .. } => {
                    copy::PR_REVIEWERS_REMOVE_FAILED
                }
                ProviderPullRequestAction::SetLabels { .. } => copy::PR_LABELS_FAILED,
                ProviderPullRequestAction::SetText { .. } => copy::PR_TEXT_FAILED,
            },
            Self::Checkout(_) => copy::PR_CHECKOUT_FAILED,
            Self::Review(_) => copy::REVIEW_SUBMIT_FAILED,
            Self::Comment { .. } => copy::PR_COMMENT_FAILED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestCommandOutcome {
    Done,
    Noted(String),
    Uncertain(String),
    DraftsChanged(Vec<PendingRow>),
}

impl From<ProviderPullRequestActionReceipt> for PullRequestCommandOutcome {
    fn from(receipt: ProviderPullRequestActionReceipt) -> Self {
        if receipt.confirmed {
            Self::Done
        } else {
            Self::Uncertain(shown(&receipt.detail).to_owned())
        }
    }
}

#[derive(Debug, Clone)]
pub enum PullRequestBarEffect {
    None,
    OpenReview(ReviewTarget),
    OpenInBrowser(ReviewTarget),
    StartStack(PlanSeed),
    Copy(String, &'static str),
    Run(PullRequestCommand),
    SearchReviewers(String),
    CountDrafts(u64, Box<ReviewCommand>),
    Refused(&'static str),
    Failed(Error),
}

fn account_block(row: &PullRequestRowView, bar: &PullRequestBarView) -> Option<&'static str> {
    if bar.busy {
        Some(copy::PR_ACTION_BUSY.as_str())
    } else if row.account_unavailable {
        Some(copy::PR_ACTION_ACCOUNT_UNAVAILABLE.as_str())
    } else {
        bar.read_only.then_some(copy::PR_TOKEN_READ_ONLY.as_str())
    }
}

fn write_block(row: &PullRequestRowView, bar: &PullRequestBarView) -> Option<&'static str> {
    account_block(row, bar)
        .or_else(|| row.head.is_none().then_some(copy::PR_ACTION_NO_HEAD.as_str()))
}

pub fn comment_block(row: &PullRequestRowView, bar: &PullRequestBarView) -> Option<&'static str> {
    account_block(row, bar)
        .or_else(|| bar.comment_draft.trim().is_empty().then_some(copy::PR_COMMENT_EMPTY.as_str()))
}

fn review_command(
    row: &PullRequestRowView,
    verdict: ReviewVerdict,
    body: String,
    shown_drafts: Vec<PendingRow>,
) -> Result<ReviewCommand> {
    let (repository, expected_head) = pinned(row)?;
    Ok(ReviewCommand {
        submit: ProviderReviewSubmit {
            repository,
            number: row.number,
            expected_head,
            action: verdict.action(),
            body,
        },
        verdict,
        review: WorkspaceReview {
            connection_id: row.connection_id.clone(),
            remote_id: row.repository_remote_id.clone(),
            full_path: row.repository.clone(),
            number: row.number,
        },
        shown_drafts,
    })
}

pub fn control_block(
    control: PullRequestControl,
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
) -> Option<&'static str> {
    match control {
        PullRequestControl::Checkout => {
            if bar.busy {
                Some(copy::PR_ACTION_BUSY.as_str())
            } else if row.head.is_none() {
                Some(copy::PR_ACTION_NO_HEAD.as_str())
            } else if !bar.local_repository_open {
                Some(copy::PR_ACTION_NO_LOCAL_REPOSITORY.as_str())
            } else {
                None
            }
        }
        PullRequestControl::Merge => write_block(row, bar).or_else(|| {
            if !row.is_open() {
                Some(copy::PR_ACTION_NOT_OPEN.as_str())
            } else if row.detail.draft {
                Some(copy::PR_ACTION_DRAFT.as_str())
            } else if bar.merge_gate != MergeGate::Open {
                bar.merge_gate.reason()
            } else if bar.mode != ProviderMergeMode::Direct {
                None
            } else if row.provider_kind != Some(ProviderKind::GitHub)
                && row.detail.unsuccessful_checks.is_some_and(|count| count > 0)
            {
                Some(copy::PR_ACTION_CHECKS_FAILING.as_str())
            } else {
                row.detail.checks_block
            }
        }),
        PullRequestControl::Review => write_block(row, bar)
            .or_else(|| (!row.is_open()).then_some(copy::REVIEW_VERDICT_NOT_OPEN.as_str())),
        PullRequestControl::Close => write_block(row, bar)
            .or_else(|| (!row.is_open()).then_some(copy::PR_ACTION_NOT_OPEN.as_str())),
        PullRequestControl::Reviewers | PullRequestControl::Labels => write_block(row, bar)
            .or_else(|| {
                (row.repository_can_write == Some(false))
                    .then_some(copy::PR_REVIEWER_READ_ONLY.as_str())
            })
            .or_else(|| (!row.is_open()).then_some(copy::PR_ACTION_NOT_OPEN.as_str())),
        PullRequestControl::Reopen => write_block(row, bar).or_else(|| {
            (row.detail.state != Some(PrQueryState::Closed))
                .then_some(copy::PR_ACTION_NOT_CLOSED.as_str())
        }),
        PullRequestControl::MarkReady => write_block(row, bar).or_else(|| {
            if !row.is_open() {
                Some(copy::PR_ACTION_NOT_OPEN.as_str())
            } else if !row.detail.draft {
                Some(copy::PR_ACTION_NOT_DRAFT.as_str())
            } else {
                None
            }
        }),
        PullRequestControl::ConvertToDraft => write_block(row, bar).or_else(|| {
            if !row.is_open() {
                Some(copy::PR_ACTION_NOT_OPEN.as_str())
            } else if row.detail.draft {
                Some(copy::PR_ACTION_ALREADY_DRAFT.as_str())
            } else {
                None
            }
        }),
        PullRequestControl::RerunChecks => write_block(row, bar).or_else(|| {
            (!row.detail.unsuccessful_checks.is_some_and(|count| count > 0))
                .then_some(copy::PR_ACTION_NO_FAILED_CHECKS.as_str())
        }),
    }
}

pub fn verdict_control_block(
    verdict: ReviewVerdict,
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
) -> Option<&'static str> {
    control_block(PullRequestControl::Review, row, bar).or_else(|| {
        if row.viewer.authored && verdict != ReviewVerdict::Comment {
            return Some(copy::PR_ACTION_OWN_PULL_REQUEST.as_str());
        }
        verdict_block(verdict, row.is_open(), Some(offered_verdicts(row.provider_kind)))
    })
}

fn pinned(row: &PullRequestRowView) -> Result<(ProviderRepository, String)> {
    let head = row
        .head
        .as_ref()
        .ok_or_else(|| Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() })?;
    Ok((ReviewTarget::from_row(row).repository()?, head.oid.clone()))
}

fn action_request(
    row: &PullRequestRowView,
    action: ProviderPullRequestAction,
) -> Result<PullRequestCommand> {
    let (repository, expected_head) = pinned(row)?;
    Ok(PullRequestCommand::Action(ProviderPullRequestActionRequest {
        repository,
        number: row.number,
        expected_head,
        action,
    }))
}

const LABEL_SEPARATOR: char = ',';
const GITHUB_LABEL_MAX_BYTES: usize = 50;

fn current_labels(labels: Option<&[LabelView]>) -> std::result::Result<Vec<String>, &'static str> {
    labels
        .map(|labels| labels.iter().map(|label| label.name.clone()).collect())
        .ok_or(copy::PR_LABELS_UNKNOWN.as_str())
}

pub fn labels_after_add(
    labels: Option<&[LabelView]>,
    draft: &str,
) -> std::result::Result<Vec<String>, &'static str> {
    let name = draft.trim();
    if name.is_empty() {
        return Err(copy::PR_LABEL_EMPTY.as_str());
    }
    if name.contains(LABEL_SEPARATOR) {
        return Err(copy::PR_LABEL_SEPARATOR.as_str());
    }
    if name.len() > GITHUB_LABEL_MAX_BYTES {
        return Err(copy::PR_LABEL_TOO_LONG.as_str());
    }
    let mut labels = current_labels(labels)?;
    if labels.iter().any(|label| label.eq_ignore_ascii_case(name)) {
        return Err(copy::PR_LABEL_DUPLICATE.as_str());
    }
    labels.push(name.to_owned());
    Ok(labels)
}

pub fn labels_after_remove(
    labels: Option<&[LabelView]>,
    name: &str,
) -> std::result::Result<Vec<String>, &'static str> {
    let mut labels = current_labels(labels)?;
    let position =
        labels.iter().position(|label| label == name).ok_or(copy::PR_LABEL_MISSING.as_str())?;
    labels.remove(position);
    Ok(labels)
}

fn checkout_command(row: &PullRequestRowView) -> Result<PullRequestCommand> {
    let head = row
        .head
        .as_ref()
        .ok_or_else(|| Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() })?;
    Ok(PullRequestCommand::Checkout(PullRequestCheckoutTarget {
        repository: ReviewTarget::from_row(row).repository()?,
        number: row.number,
        expected_head: head.oid.clone(),
    }))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestBarState {
    revision: u64,
    target: Option<MergeTarget>,
    options: Option<ProviderMergeOptions>,
    loading: bool,
    reported_failures: HashSet<Discriminant<Error>>,
    overflow_open: bool,
    merge_menu_open: bool,
    merge_method: ProviderMergeMethod,
    pending: Option<PendingWrite>,
    reviewer_draft: String,
    label_draft: String,
    adding_label: bool,
    comment_drafts: HashMap<CommentDraftKey, String>,
    posting_comments: HashSet<CommentDraftKey>,
    held_summaries: HashMap<CommentDraftKey, String>,
    reviewer_pool: ReviewerPool,
    reviewer_provider: Vec<ProviderReviewerCandidate>,
    reviewer_open: bool,
    reviewer_revision: u64,
    reviewer_searching: bool,
    reviewer_queued: Option<String>,
    reported_reviewer_failures: HashSet<Discriminant<Error>>,
    adding_reviewer: bool,
    verdict: ReviewForm,
    submitted: Option<ReviewForm>,
    verdict_revision: u64,
    busy: bool,
}

impl PullRequestBarState {
    pub fn view(&self, local_repository_open: bool) -> PullRequestBarView {
        PullRequestBarView {
            mode: ProviderMergeMode::Direct,
            allowed: [true; 3],
            admin_direct: false,
            provider: None,
            fast_forward: false,
            read_only: false,
            merge_gate: MergeGate::Open,
            reviewer_draft: self.reviewer_draft.clone(),
            label_draft: self.label_draft.clone(),
            comment_draft: String::new(),
            reviewer_suggestions: if self.reviewer_open {
                self.ranked_reviewers()
            } else {
                Vec::new()
            },
            overflow_open: self.overflow_open,
            merge_menu_open: self.merge_menu_open,
            merge_method: self.merge_method,
            busy: self.busy,
            local_repository_open,
            review_open: false,
            verdict: self.verdict.clone(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            verdict_revision: self.verdict_revision.wrapping_add(1),
            reviewer_revision: self.reviewer_revision.wrapping_add(1),
            comment_drafts: std::mem::take(&mut self.comment_drafts),
            posting_comments: std::mem::take(&mut self.posting_comments),
            held_summaries: std::mem::take(&mut self.held_summaries),
            ..Self::default()
        };
    }

    pub fn unsent_text(&self) -> Vec<::texts::Text> {
        let verdict = (!self.verdict.body.trim().is_empty() || !self.held_summaries.is_empty())
            .then_some(copy::REVIEW_UNSENT_QUICK_REVIEW);
        let comment = self
            .comment_drafts
            .iter()
            .any(|(key, draft)| !self.posting_comments.contains(key) && !draft.trim().is_empty())
            .then_some(copy::REVIEW_UNSENT_PR_COMMENT);
        verdict.into_iter().chain(comment).collect()
    }

    pub fn typed_texts(&self) -> impl Iterator<Item = &str> {
        let summaries = self.held_summaries.values().chain(self.comment_drafts.values());
        std::iter::once(self.verdict.body.as_str()).chain(summaries.map(String::as_str))
    }

    pub fn discard_unsent_text(&mut self) {
        self.verdict.close();
        self.submitted = None;
        self.held_summaries.clear();
        self.comment_drafts.retain(|key, _| self.posting_comments.contains(key));
    }

    pub fn show_sent_drafts(&mut self, revision: u64, rows: Vec<PendingRow>) {
        if revision == self.verdict_revision {
            self.verdict.show_sent_drafts(rows);
        }
    }

    pub fn reopen_verdict(&mut self, rows: Vec<PendingRow>) -> bool {
        let Some(mut form) = self.submitted.take() else {
            return false;
        };
        form.show_sent_drafts(rows);
        self.verdict = form;
        true
    }

    pub fn finish(&mut self, delivered: bool, posted: Option<&PostedComment>) -> bool {
        self.busy = false;
        if delivered {
            self.target = None;
        }
        if delivered && self.adding_reviewer {
            self.reviewer_draft.clear();
            self.reviewer_provider.clear();
        }
        if delivered && self.adding_label {
            self.label_draft.clear();
        }
        if let Some(comment) = posted {
            self.posting_comments.remove(&comment.key);
            let unchanged = self
                .comment_drafts
                .get(&comment.key)
                .is_some_and(|draft| draft.trim() == comment.body);
            if delivered && unchanged {
                self.comment_drafts.remove(&comment.key);
            }
        }
        self.adding_reviewer = false;
        self.adding_label = false;
        delivered && posted.is_some()
    }

    pub fn confirmation(&self, row: &PullRequestRowView) -> Option<ManagementConfirmation> {
        let pending = self.pending?;
        let subject = copy::pr_action_subject(&row.reference, &row.title);
        Some(match pending {
            PendingWrite::Merge(method) => {
                let view = self.view_for(row, false);
                if !view.accepts(method) {
                    return None;
                }
                let confirm = view.merge_label(method);
                let gitlab = view.provider == Some(ProviderKind::GitLab);
                let warning = match view.mode {
                    ProviderMergeMode::Direct if gitlab => copy::PR_GITLAB_MERGE_WARNING,
                    ProviderMergeMode::Enqueue if gitlab => copy::PR_GITLAB_TRAIN_WARNING,
                    ProviderMergeMode::EnableAuto if gitlab => copy::PR_GITLAB_AUTO_WARNING,
                    ProviderMergeMode::DisableAuto if gitlab => copy::PR_GITLAB_CANCEL_WARNING,
                    ProviderMergeMode::Direct => copy::PR_CONFIRM_MERGE_WARNING,
                    ProviderMergeMode::EnableAuto => copy::PR_AUTO_WARNING,
                    ProviderMergeMode::EnableAutoQueue => copy::PR_AUTO_QUEUE_WARNING,
                    ProviderMergeMode::DisableAuto => copy::PR_DISABLE_WARNING,
                    ProviderMergeMode::Enqueue => copy::PR_ENQUEUE_WARNING,
                    ProviderMergeMode::Dequeue => copy::PR_DEQUEUE_WARNING,
                    ProviderMergeMode::Blocked => return None,
                };
                ManagementConfirmation {
                    title: if view.mode == ProviderMergeMode::Direct {
                        copy::PR_CONFIRM_MERGE_TITLE.as_str()
                    } else {
                        confirm
                    },
                    warning: warning.as_str(),
                    confirm,
                    subject,
                }
            }
            PendingWrite::AdminMerge(method) => {
                let view = self.view_for(row, false);
                if !view.accepts_admin(method) {
                    return None;
                }
                let confirm = view.admin_label(method);
                let (title, warning) = if view.provider == Some(ProviderKind::GitLab) {
                    (confirm, copy::PR_SKIP_TRAIN_WARNING.as_str())
                } else {
                    (
                        copy::PR_CONFIRM_ADMIN_MERGE_TITLE.as_str(),
                        copy::PR_CONFIRM_ADMIN_MERGE_WARNING.as_str(),
                    )
                };
                ManagementConfirmation { title, warning, confirm, subject }
            }
            PendingWrite::Close => ManagementConfirmation {
                title: copy::PR_CONFIRM_CLOSE_TITLE.as_str(),
                warning: copy::PR_CONFIRM_CLOSE_WARNING.as_str(),
                confirm: copy::PR_ACTION_CLOSE.as_str(),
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
        let view = self.view_for(row, local_repository_open);
        match action {
            PullRequestBarAction::OpenReview => {
                self.overflow_open = false;
                PullRequestBarEffect::OpenReview(ReviewTarget::from_row(row))
            }
            PullRequestBarAction::OpenInBrowser => {
                self.overflow_open = false;
                PullRequestBarEffect::OpenInBrowser(ReviewTarget::from_row(row))
            }
            PullRequestBarAction::StartStack => {
                self.overflow_open = false;
                let seed = row.head.as_ref().map(|head| {
                    PlanSeed::of_pull_request(
                        head.branch.as_deref(),
                        head.from_fork,
                        &row.title,
                        &head.oid,
                    )
                });
                match seed {
                    Some(Ok(seed)) if row.is_open() && view.local_repository_open => {
                        PullRequestBarEffect::StartStack(seed)
                    }
                    Some(Err(error)) => PullRequestBarEffect::Failed(error),
                    _ => PullRequestBarEffect::Refused(copy::PR_START_STACK_UNAVAILABLE.as_str()),
                }
            }
            PullRequestBarAction::OpenChecks
            | PullRequestBarAction::TakeOffline
            | PullRequestBarAction::Defer => {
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
            PullRequestBarAction::Copy(text, line) => {
                self.overflow_open = false;
                PullRequestBarEffect::Copy(text, line)
            }
            PullRequestBarAction::Cancel => {
                self.pending = None;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::Merge(method) => {
                self.merge_menu_open = false;
                if !view.accepts(method) {
                    return PullRequestBarEffect::Refused(match view.merge_gate {
                        MergeGate::Blocked(reason) => reason,
                        MergeGate::Open => copy::pr_merge_blocked(row.provider_kind),
                    });
                }
                self.merge_method = method;
                self.stage(PullRequestControl::Merge, PendingWrite::Merge(method), row, &view)
            }
            PullRequestBarAction::MergeShortcut => {
                self.merge_shortcut(row, view, |mode| mode == ProviderMergeMode::Direct)
            }
            PullRequestBarAction::AutoMergeShortcut => self.merge_shortcut(row, view, |mode| {
                matches!(mode, ProviderMergeMode::EnableAuto | ProviderMergeMode::EnableAutoQueue)
            }),
            PullRequestBarAction::AdminMerge(method) => {
                self.merge_menu_open = false;
                if !view.accepts_admin(method) {
                    return PullRequestBarEffect::Refused(copy::pr_merge_blocked(
                        row.provider_kind,
                    ));
                }
                self.merge_method = method;
                self.stage(PullRequestControl::Merge, PendingWrite::AdminMerge(method), row, &view)
            }
            PullRequestBarAction::Close => {
                self.overflow_open = false;
                self.stage(PullRequestControl::Close, PendingWrite::Close, row, &view)
            }
            PullRequestBarAction::EditReviewerDraft(text) => {
                self.reviewer_draft = text;
                self.reviewer_open = true;
                self.reviewer_provider.clear();
                self.reviewer_queued = None;
                self.reviewer_revision = self.reviewer_revision.wrapping_add(1);
                let query = self.reviewer_draft.trim();
                self.reviewer_searching = query.chars().count() >= REVIEWER_QUERY_MIN_CHARS
                    && !row.account_unavailable
                    && row.repository_can_write != Some(false);
                if self.reviewer_searching {
                    PullRequestBarEffect::SearchReviewers(query.to_owned())
                } else {
                    PullRequestBarEffect::None
                }
            }
            PullRequestBarAction::DismissReviewerSuggestions => {
                self.reviewer_open = false;
                self.reviewer_queued = None;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::AddReviewer => {
                let login = self.reviewer_draft.trim().to_owned();
                self.add_reviewer(login, row, &view)
            }
            PullRequestBarAction::PickReviewer(login) => self.add_reviewer(login, row, &view),
            PullRequestBarAction::RemoveReviewer(login) => self.run(
                PullRequestControl::Reviewers,
                row,
                &view,
                action_request(
                    row,
                    ProviderPullRequestAction::RemoveReviewers { reviewers: vec![login] },
                ),
            ),
            PullRequestBarAction::EditLabelDraft(text) => {
                self.label_draft = text;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::AddLabel => {
                let effect = self.set_labels(
                    labels_after_add(row.detail.labels.as_deref(), &self.label_draft),
                    row,
                    &view,
                );
                self.adding_label = matches!(effect, PullRequestBarEffect::Run(_));
                effect
            }
            PullRequestBarAction::RemoveLabel(name) => self.set_labels(
                labels_after_remove(row.detail.labels.as_deref(), &name),
                row,
                &view,
            ),
            PullRequestBarAction::EditCommentDraft(text) => {
                self.comment_drafts.insert(CommentDraftKey::of(row), text);
                PullRequestBarEffect::None
            }
            PullRequestBarAction::PostComment => {
                if let Some(reason) = comment_block(row, &view) {
                    return PullRequestBarEffect::Refused(reason);
                }
                match ReviewTarget::from_row(row).repository() {
                    Ok(repository) => {
                        self.busy = true;
                        self.posting_comments.insert(CommentDraftKey::of(row));
                        PullRequestBarEffect::Run(PullRequestCommand::Comment {
                            draft_key: CommentDraftKey::of(row),
                            request: ProviderIssueCommentRequest {
                                repository,
                                number: row.number,
                                body: view.comment_draft.trim().to_owned(),
                            },
                        })
                    }
                    Err(error) => PullRequestBarEffect::Failed(error),
                }
            }
            PullRequestBarAction::OpenVerdict(verdict) => {
                self.overflow_open = false;
                match verdict_control_block(verdict, row, &view) {
                    Some(reason) => PullRequestBarEffect::Refused(reason),
                    None => {
                        self.verdict.open(verdict);
                        if let Some(body) = self.held_summaries.remove(&CommentDraftKey::of(row)) {
                            self.verdict.body = body;
                        }
                        self.verdict
                            .set_approval_without_body(approval_rejects_body(row.provider_kind));
                        self.verdict_revision = self.verdict_revision.wrapping_add(1);
                        match review_command(row, verdict, String::new(), Vec::new()) {
                            Ok(command) => PullRequestBarEffect::CountDrafts(
                                self.verdict_revision,
                                Box::new(command),
                            ),
                            Err(error) => PullRequestBarEffect::Failed(error),
                        }
                    }
                }
            }
            PullRequestBarAction::TypeVerdictBody(body) => {
                self.verdict.body = body;
                PullRequestBarEffect::None
            }
            PullRequestBarAction::CancelVerdict => {
                self.verdict.close();
                PullRequestBarEffect::None
            }
            PullRequestBarAction::DismissVerdict => {
                if !self.verdict.body.trim().is_empty() {
                    let body = self.verdict.body.to_owned();
                    self.held_summaries.insert(CommentDraftKey::of(row), body);
                }
                self.verdict.close();
                PullRequestBarEffect::None
            }
            PullRequestBarAction::SubmitVerdict => {
                let Some(verdict) = self.verdict.verdict() else {
                    return PullRequestBarEffect::Refused(copy::REVIEW_VERDICT_REQUIRED.as_str());
                };
                if let Some(reason) =
                    verdict_control_block(verdict, row, &view).or_else(|| self.verdict.block())
                {
                    return PullRequestBarEffect::Refused(reason);
                }
                let shown = self.verdict.sent_drafts().to_vec();
                self.submitted = Some(self.verdict.clone());
                let command = self
                    .verdict
                    .begin_submit()
                    .and_then(|body| review_command(row, verdict, body, shown))
                    .map(|command| PullRequestCommand::Review(Box::new(command)));
                self.run(PullRequestControl::Review, row, &view, command)
            }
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
            PullRequestBarAction::ConvertToDraft => self.run(
                PullRequestControl::ConvertToDraft,
                row,
                &view,
                action_request(row, ProviderPullRequestAction::ConvertToDraft),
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

    fn set_labels(
        &mut self,
        labels: std::result::Result<Vec<String>, &'static str>,
        row: &PullRequestRowView,
        view: &PullRequestBarView,
    ) -> PullRequestBarEffect {
        match labels {
            Ok(labels) => self.run(
                PullRequestControl::Labels,
                row,
                view,
                action_request(row, ProviderPullRequestAction::SetLabels { labels }),
            ),
            Err(reason) => PullRequestBarEffect::Refused(reason),
        }
    }

    fn merge_shortcut(
        &mut self,
        row: &PullRequestRowView,
        view: PullRequestBarView,
        applies: fn(ProviderMergeMode) -> bool,
    ) -> PullRequestBarEffect {
        if !applies(view.mode) || control_block(PullRequestControl::Merge, row, &view).is_some() {
            return PullRequestBarEffect::None;
        }
        match view.primary_action() {
            PullRequestBarAction::Merge(method) if view.accepts(method) => {
                self.merge_menu_open = false;
                self.merge_method = method;
                self.stage(PullRequestControl::Merge, PendingWrite::Merge(method), row, &view)
            }
            _ => PullRequestBarEffect::None,
        }
    }

    fn ranked_reviewers(&self) -> Vec<ReviewerSuggestion> {
        rank_reviewer_suggestions(
            &self.reviewer_draft,
            &self.reviewer_pool,
            &self.reviewer_provider,
        )
    }

    pub fn begin_reviewer_search(&mut self, pool: ReviewerPool) -> u64 {
        self.reviewer_pool = pool;
        self.reviewer_revision
    }

    pub fn is_current_reviewer_revision(&self, revision: u64) -> bool {
        revision == self.reviewer_revision
    }

    pub fn finish_reviewer_search(
        &mut self,
        revision: u64,
        found: Result<Vec<ProviderReviewerCandidate>>,
    ) -> ReviewerSearchOutcome {
        if revision != self.reviewer_revision {
            return ReviewerSearchOutcome::Superseded;
        }
        self.reviewer_searching = false;
        let queued = self.reviewer_queued.take();
        match found {
            Ok(candidates) => {
                self.reviewer_provider = candidates;
                match queued {
                    Some(login) => ReviewerSearchOutcome::Resolved(login),
                    None => ReviewerSearchOutcome::Settled,
                }
            }
            Err(error) => ReviewerSearchOutcome::Failed {
                error: self
                    .reported_reviewer_failures
                    .insert(discriminant(&error))
                    .then_some(error),
                queued_dropped: queued.is_some(),
            },
        }
    }

    fn add_reviewer(
        &mut self,
        login: String,
        row: &PullRequestRowView,
        view: &PullRequestBarView,
    ) -> PullRequestBarEffect {
        self.reviewer_queued = None;
        if login.is_empty() {
            return PullRequestBarEffect::Refused(copy::PR_REVIEWER_EMPTY.as_str());
        }
        if let Some(reason) = control_block(PullRequestControl::Reviewers, row, view) {
            return PullRequestBarEffect::Refused(reason);
        }
        let Some(accepted) = accepted_reviewer(&login, &self.ranked_reviewers()).map(str::to_owned)
        else {
            if self.reviewer_searching {
                self.reviewer_queued = Some(login);
                return PullRequestBarEffect::None;
            }
            return PullRequestBarEffect::Refused(copy::PR_REVIEWER_UNKNOWN.as_str());
        };
        let effect = self.run(
            PullRequestControl::Reviewers,
            row,
            view,
            action_request(
                row,
                ProviderPullRequestAction::RequestReviewers { reviewers: vec![accepted.clone()] },
            ),
        );
        self.adding_reviewer = matches!(effect, PullRequestBarEffect::Run(_));
        if self.adding_reviewer {
            self.reviewer_draft = accepted;
            self.reviewer_open = false;
        }
        effect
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
                if !view.accepts(method) {
                    return PullRequestBarEffect::Refused(copy::pr_merge_unavailable(
                        row.provider_kind,
                    ));
                }
                let action = match view.mode {
                    ProviderMergeMode::Direct => ProviderPullRequestAction::Merge { method },
                    ProviderMergeMode::EnableAuto => {
                        ProviderPullRequestAction::EnableAutoMerge { method: Some(method) }
                    }
                    ProviderMergeMode::EnableAutoQueue => {
                        ProviderPullRequestAction::EnableAutoMerge { method: None }
                    }
                    ProviderMergeMode::DisableAuto => ProviderPullRequestAction::DisableAutoMerge,
                    ProviderMergeMode::Enqueue => ProviderPullRequestAction::Enqueue,
                    ProviderMergeMode::Dequeue => ProviderPullRequestAction::Dequeue,
                    ProviderMergeMode::Blocked => {
                        return PullRequestBarEffect::Refused(copy::pr_merge_blocked(
                            row.provider_kind,
                        ));
                    }
                };
                (PullRequestControl::Merge, action)
            }
            PendingWrite::AdminMerge(method) => {
                if !view.accepts_admin(method) {
                    return PullRequestBarEffect::Refused(copy::pr_merge_unavailable(
                        row.provider_kind,
                    ));
                }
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct MergeTarget {
    provider: Option<ProviderKind>,
    connection: String,
    repository: String,
    number: u64,
    head: String,
}

impl MergeTarget {
    fn matches(&self, row: &PullRequestRowView) -> bool {
        row.connection_id == self.connection
            && row.repository_remote_id == self.repository
            && row.number == self.number
            && row.head.as_ref().is_some_and(|head| head.oid == self.head)
    }
}

impl PullRequestBarView {
    pub fn allows(&self, method: ProviderMergeMethod) -> bool {
        MERGE_METHODS
            .into_iter()
            .zip(self.allowed)
            .any(|(candidate, enabled)| candidate == method && enabled)
    }

    pub fn merge_label(&self, method: ProviderMergeMethod) -> &'static str {
        let gitlab = self.provider == Some(ProviderKind::GitLab);
        match self.mode {
            ProviderMergeMode::Direct if self.fast_forwards(method) => {
                copy::PR_FAST_FORWARD_MERGE.as_str()
            }
            ProviderMergeMode::Direct => merge_button_label(method).as_str(),
            ProviderMergeMode::EnableAuto if gitlab => match method {
                ProviderMergeMethod::Squash => copy::PR_SQUASH_WHEN_PIPELINE.as_str(),
                _ => copy::PR_MERGE_WHEN_PIPELINE.as_str(),
            },
            ProviderMergeMode::DisableAuto if gitlab => copy::PR_CANCEL_AUTO_MERGE.as_str(),
            ProviderMergeMode::Enqueue if gitlab => copy::PR_ADD_TO_TRAIN.as_str(),
            ProviderMergeMode::EnableAuto => match method {
                ProviderMergeMethod::Merge => copy::PR_AUTO_MERGE.as_str(),
                ProviderMergeMethod::Squash => copy::PR_AUTO_SQUASH.as_str(),
                ProviderMergeMethod::Rebase => copy::PR_AUTO_REBASE.as_str(),
            },
            ProviderMergeMode::EnableAutoQueue => copy::PR_AUTO_QUEUE.as_str(),
            ProviderMergeMode::DisableAuto => copy::PR_DISABLE_AUTO.as_str(),
            ProviderMergeMode::Enqueue => copy::PR_ENQUEUE.as_str(),
            ProviderMergeMode::Dequeue => copy::PR_DEQUEUE.as_str(),
            ProviderMergeMode::Blocked if self.admin_direct => self.admin_label(method),
            ProviderMergeMode::Blocked => copy::PR_ACTION_MERGE.as_str(),
        }
    }

    pub fn menu_label(&self, method: ProviderMergeMethod) -> &'static str {
        match self.mode {
            ProviderMergeMode::Direct if !self.fast_forwards(method) => {
                merge_method_label(method).as_str()
            }
            _ => self.merge_label(method),
        }
    }

    pub fn admin_label(&self, method: ProviderMergeMethod) -> &'static str {
        match (self.provider, method) {
            (Some(ProviderKind::GitLab), ProviderMergeMethod::Squash) => {
                copy::PR_SKIP_TRAIN_SQUASH.as_str()
            }
            (Some(ProviderKind::GitLab), _) => copy::PR_SKIP_TRAIN.as_str(),
            _ => admin_merge_label(method).as_str(),
        }
    }

    fn fast_forwards(&self, method: ProviderMergeMethod) -> bool {
        self.fast_forward && method == ProviderMergeMethod::Merge
    }

    pub fn selects_method(&self) -> bool {
        matches!(self.mode, ProviderMergeMode::Direct | ProviderMergeMode::EnableAuto)
    }

    pub fn accepts_admin(&self, method: ProviderMergeMethod) -> bool {
        self.admin_direct && self.allows(method)
    }

    pub fn primary_action(&self) -> PullRequestBarAction {
        if self.mode == ProviderMergeMode::Blocked {
            PullRequestBarAction::AdminMerge(self.merge_method)
        } else {
            PullRequestBarAction::Merge(self.merge_method)
        }
    }

    fn accepts(&self, method: ProviderMergeMethod) -> bool {
        match self.mode {
            ProviderMergeMode::Direct | ProviderMergeMode::EnableAuto => self.allows(method),
            ProviderMergeMode::Blocked => false,
            _ => true,
        }
    }
}

impl PullRequestBarState {
    pub fn merge_provider(&self) -> Option<ProviderKind> {
        self.target.as_ref().and_then(|target| target.provider)
    }

    pub fn begin_merge_options(&mut self, row: &PullRequestRowView, force: bool) -> Option<u64> {
        let eligible = row.provider_kind.is_some()
            && row.is_open()
            && !row.detail.draft
            && !row.account_unavailable
            && row.head.is_some();
        let current = self.target.as_ref().is_some_and(|target| target.matches(row));
        let settled =
            self.options.as_ref().is_some_and(|options| options.mode != ProviderMergeMode::Blocked);
        if eligible && current && !force && (self.loading || settled) {
            return None;
        }
        self.revision = self.revision.wrapping_add(1);
        if !eligible || !current {
            self.options = None;
            self.target = None;
            self.loading = false;
            self.merge_menu_open = false;
            self.reported_failures.clear();
            if matches!(self.pending, Some(PendingWrite::Merge(_) | PendingWrite::AdminMerge(_))) {
                self.pending = None;
            }
        }
        if !eligible {
            return None;
        }
        self.target = Some(MergeTarget {
            provider: row.provider_kind,
            connection: row.connection_id.clone(),
            repository: row.repository_remote_id.clone(),
            number: row.number,
            head: row.head.as_ref()?.oid.clone(),
        });
        self.loading = self.options.is_none();
        Some(self.revision)
    }

    pub fn finish_merge_options(
        &mut self,
        revision: u64,
        loaded: Result<ProviderMergeOptions>,
    ) -> Option<Error> {
        if revision != self.revision {
            return None;
        }
        self.loading = false;
        match loaded {
            Ok(options) => {
                self.reported_failures.clear();
                if self.options.as_ref() != Some(&options) {
                    self.merge_menu_open = false;
                    if matches!(
                        self.pending,
                        Some(PendingWrite::Merge(_) | PendingWrite::AdminMerge(_))
                    ) {
                        self.pending = None;
                    }
                }
                let project_default =
                    self.options.is_none() && self.merge_provider() == Some(ProviderKind::GitLab);
                if (project_default || !options.methods.contains(&self.merge_method))
                    && let Some(method) = options.methods.first()
                {
                    self.merge_method = *method;
                }
                self.options = Some(options);
                None
            }
            Err(error) => self.reported_failures.insert(discriminant(&error)).then_some(error),
        }
    }

    pub fn view_for(&self, row: &PullRequestRowView, local: bool) -> PullRequestBarView {
        let mut view = self.view(local);
        let comment_key = CommentDraftKey::of(row);
        if let Some(draft) = self.comment_drafts.get(&comment_key) {
            view.comment_draft.clone_from(draft);
        }
        view.busy |= self.posting_comments.contains(&comment_key);
        view.provider = row.provider_kind;
        if self.target.as_ref().is_none_or(|target| !target.matches(row)) {
            view.mode = ProviderMergeMode::Blocked;
            view.merge_gate = MergeGate::Blocked(copy::pr_merge_unavailable(row.provider_kind));
        } else if self.loading {
            view.mode = ProviderMergeMode::Blocked;
            view.merge_gate = MergeGate::Blocked(copy::PR_MERGE_CHECKING.as_str());
        } else if let Some(options) = &self.options {
            view.mode = options.mode;
            view.admin_direct = options.admin_direct;
            view.fast_forward = options.fast_forward;
            view.read_only = options.read_only;
            view.allowed = MERGE_METHODS.map(|method| options.methods.contains(&method));
            if !view.accepts(view.merge_method) && !view.accepts_admin(view.merge_method) {
                view.merge_gate = MergeGate::Blocked(copy::pr_merge_blocked(row.provider_kind));
            }
        } else {
            view.mode = ProviderMergeMode::Blocked;
            view.merge_gate = MergeGate::Blocked(copy::pr_merge_unavailable(row.provider_kind));
        }
        view
    }
}
