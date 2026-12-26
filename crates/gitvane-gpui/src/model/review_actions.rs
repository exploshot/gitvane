use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderReviewAction};
use shared_types::pull_request_ipc::PrReviewDecision;
use shared_types::review_draft_ipc::ReviewDraftVerdictDto;

use crate::copy;
use crate::model::PendingRow;

pub const MAX_REVIEW_BODY_BYTES: usize = 65_536;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ReviewVerdict {
        Comment => (
            ProviderReviewAction::Comment,
            None,
            ReviewDraftVerdictDto::Commented,
            copy::REVIEW_VERDICT_COMMENT,
            copy::REVIEW_DIALOG_COMMENT,
            "comment",
        ),
        Approve => (
            ProviderReviewAction::Approve,
            Some(PrReviewDecision::Approved),
            ReviewDraftVerdictDto::Approved,
            copy::REVIEW_VERDICT_APPROVE,
            copy::REVIEW_DIALOG_APPROVE,
            "approve",
        ),
        RequestChanges => (
            ProviderReviewAction::RequestChanges,
            Some(PrReviewDecision::ChangesRequested),
            ReviewDraftVerdictDto::ChangesRequested,
            copy::REVIEW_VERDICT_REQUEST_CHANGES,
            copy::REVIEW_DIALOG_REQUEST_CHANGES,
            "request-changes",
        ),
    }
    action: ProviderReviewAction = 0;
    decision: Option<PrReviewDecision> = 1;
    draft_verdict: ReviewDraftVerdictDto = 2;
    label: &'static str = 3;
    dialog_title: &'static str = 4;
    slug: &'static str = 5;
}

impl ReviewVerdict {
    pub const ALL: [Self; 3] = [Self::Comment, Self::Approve, Self::RequestChanges];
}

pub fn verdict_block(
    verdict: ReviewVerdict,
    open: bool,
    offered: Option<&[ProviderReviewAction]>,
) -> Option<&'static str> {
    if !open {
        return Some(copy::REVIEW_VERDICT_NOT_OPEN);
    }
    offered
        .filter(|actions| !actions.contains(&verdict.action()))
        .map(|_| copy::REVIEW_VERDICT_NOT_OFFERED)
}

pub fn offered_verdicts(kind: Option<ProviderKind>) -> &'static [ProviderReviewAction] {
    match kind {
        Some(ProviderKind::GitHub | ProviderKind::Forgejo) => &[
            ProviderReviewAction::Comment,
            ProviderReviewAction::Approve,
            ProviderReviewAction::RequestChanges,
        ],
        Some(ProviderKind::GitLab) => {
            &[ProviderReviewAction::Comment, ProviderReviewAction::Approve]
        }
        _ => &[ProviderReviewAction::Comment],
    }
}

pub fn body_block(verdict: ReviewVerdict, body: &str) -> Option<&'static str> {
    if body.len() > MAX_REVIEW_BODY_BYTES {
        Some(copy::REVIEW_BODY_TOO_LONG)
    } else if verdict != ReviewVerdict::Approve && body.trim().is_empty() {
        Some(copy::REVIEW_COMMENT_BODY_REQUIRED)
    } else {
        None
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewForm {
    verdict: Option<ReviewVerdict>,
    body: String,
    summary_optional: bool,
    approval_without_body: bool,
    sent_drafts: Vec<PendingRow>,
    queued: QueuedBefore,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum QueuedBefore {
    #[default]
    Nothing,
    Waiting,
    SecondConfirmed,
}

pub fn approval_rejects_body(kind: Option<ProviderKind>) -> bool {
    kind == Some(ProviderKind::GitLab)
}

impl ReviewForm {
    pub fn for_provider(kind: Option<ProviderKind>) -> Self {
        Self { approval_without_body: approval_rejects_body(kind), ..Self::default() }
    }

    pub fn open(&mut self, verdict: ReviewVerdict) {
        self.verdict = Some(verdict);
        self.sent_drafts.clear();
    }

    pub fn set_waiting(&mut self, waiting: bool) {
        self.queued = match (waiting, self.queued) {
            (false, _) => QueuedBefore::Nothing,
            (true, QueuedBefore::SecondConfirmed) => QueuedBefore::SecondConfirmed,
            (true, _) => QueuedBefore::Waiting,
        };
    }

    pub fn waiting(&self) -> bool {
        self.queued != QueuedBefore::Nothing
    }

    pub fn second_confirmed(&self) -> bool {
        self.queued == QueuedBefore::SecondConfirmed
    }

    pub fn hold_second(&mut self) -> bool {
        let held = self.queued == QueuedBefore::Waiting;
        if held {
            self.queued = QueuedBefore::SecondConfirmed;
        }
        held
    }

    pub fn sent_drafts(&self) -> &[PendingRow] {
        &self.sent_drafts
    }

    pub fn show_sent_drafts(&mut self, rows: Vec<PendingRow>) {
        self.sent_drafts = rows;
    }

    pub fn close(&mut self) {
        self.dismiss();
        self.body.clear();
    }

    pub fn dismiss(&mut self) {
        self.verdict = None;
    }

    pub fn verdict(&self) -> Option<ReviewVerdict> {
        self.verdict
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn set_body(&mut self, body: String) {
        self.body = body;
    }

    pub fn set_summary_optional(&mut self, optional: bool) {
        self.summary_optional = optional;
    }

    pub fn set_approval_without_body(&mut self, required: bool) {
        self.approval_without_body = required;
    }

    pub fn block(&self) -> Option<&'static str> {
        let verdict = self.verdict?;
        if self.approval_without_body
            && verdict == ReviewVerdict::Approve
            && !self.body.trim().is_empty()
        {
            return Some(copy::REVIEW_APPROVAL_BODY_UNSUPPORTED);
        }
        match body_block(verdict, &self.body) {
            Some(copy::REVIEW_COMMENT_BODY_REQUIRED) if self.summary_optional => None,
            block => block,
        }
    }

    pub fn begin_submit(&mut self) -> Result<String> {
        if self.verdict.is_none() {
            return Err(refused(copy::REVIEW_VERDICT_REQUIRED));
        }
        if let Some(reason) = self.block() {
            return Err(refused(reason));
        }
        self.set_waiting(false);
        let body = std::mem::take(&mut self.body);
        self.verdict = None;
        Ok(body)
    }
}

pub(crate) fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
