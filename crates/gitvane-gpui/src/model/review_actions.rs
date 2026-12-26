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
    written_for: Option<String>,
    waiting: Option<QueuedReview>,
    sending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedReview {
    pub pull_request_id: String,
    pub key: String,
    pub verdict: ReviewVerdict,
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

    pub fn give_back(
        &mut self,
        verdict: ReviewVerdict,
        written_for: String,
        body: String,
        head_moved: bool,
    ) {
        let typed = std::mem::replace(&mut self.body, body);
        let newer = !typed.trim().is_empty() && typed != self.body;
        if newer {
            self.body.push_str("\n\n");
            self.body.push_str(&typed);
        }
        let same = self.verdict.map_or(!newer, |chosen| chosen == verdict);
        let preselected = same && !(head_moved && verdict == ReviewVerdict::Approve);
        self.verdict = preselected.then_some(verdict);
        self.sent_drafts.clear();
        self.written_for = Some(written_for);
        self.release();
    }

    pub fn written_for_other(&self, head: Option<&str>) -> bool {
        self.written_for.as_deref().is_some_and(|written| head != Some(written))
    }

    pub fn wait(&mut self, queued: QueuedReview) {
        self.verdict.get_or_insert(queued.verdict);
        self.waiting = Some(queued);
        self.sending = false;
    }

    pub fn waiting(&self) -> Option<&QueuedReview> {
        self.waiting.as_ref()
    }

    pub fn start_sending(&mut self) -> Option<QueuedReview> {
        let queued = self.waiting.clone().filter(|_| !self.sending)?;
        self.sending = true;
        Some(queued)
    }

    pub fn sending(&self) -> bool {
        self.sending
    }

    pub fn release(&mut self) {
        self.waiting = None;
        self.sending = false;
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
        self.written_for = None;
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
        if self.waiting.is_none() {
            self.body = body;
        }
    }

    pub fn set_summary_optional(&mut self, optional: bool) {
        self.summary_optional = optional;
    }

    pub fn set_approval_without_body(&mut self, required: bool) {
        self.approval_without_body = required;
    }

    pub fn block(&self) -> Option<&'static str> {
        let verdict = self.verdict?;
        if self.waiting.is_some() {
            return Some(copy::REVIEW_WAITING);
        }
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
        let body = std::mem::take(&mut self.body);
        self.verdict = None;
        self.written_for = None;
        Ok(body)
    }
}

pub(crate) fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
