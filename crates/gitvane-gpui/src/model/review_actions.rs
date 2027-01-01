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
            copy::COMMON_COMMENT_KOMMENTIEREN.as_str(),
            copy::COMMON_COMMENT_ON_THE_PULL_REQUEST.as_str(),
            "comment",
        ),
        Approve => (
            ProviderReviewAction::Approve,
            Some(PrReviewDecision::Approved),
            ReviewDraftVerdictDto::Approved,
            copy::COMMON_APPROVE_GENEHMIGEN.as_str(),
            copy::COMMON_APPROVE_THE_PULL_REQUEST.as_str(),
            "approve",
        ),
        RequestChanges => (
            ProviderReviewAction::RequestChanges,
            Some(PrReviewDecision::ChangesRequested),
            ReviewDraftVerdictDto::ChangesRequested,
            copy::COMMON_REQUEST_CHANGES.as_str(),
            copy::REVIEW_DIALOG_REQUEST_CHANGES.as_str(),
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
        return Some(copy::REVIEW_VERDICT_NOT_OPEN.as_str());
    }
    offered
        .filter(|actions| !actions.contains(&verdict.action()))
        .map(|_| copy::REVIEW_VERDICT_NOT_OFFERED.as_str())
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

pub fn body_block(verdict: ReviewVerdict, body: &str) -> Option<::texts::Text> {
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
    pub body: String,
    summary_optional: bool,
    approval_without_body: bool,
    sent_drafts: Vec<PendingRow>,
    pub waiting: bool,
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

    pub fn give_back(&mut self, verdict: ReviewVerdict, body: String) {
        let typed = std::mem::replace(&mut self.body, body);
        let untouched = typed.trim().is_empty() && self.verdict.is_none();
        if !typed.trim().is_empty() && typed != self.body {
            self.body.push_str("\n\n");
            self.body.push_str(&typed);
        }
        let own = untouched || self.verdict == Some(verdict);
        self.verdict = (own && verdict != ReviewVerdict::Approve).then_some(verdict);
        self.sent_drafts.clear();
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
            return Some(copy::REVIEW_APPROVAL_BODY_UNSUPPORTED.as_str());
        }
        match body_block(verdict, &self.body) {
            Some(refusal)
                if self.summary_optional
                    && refusal == copy::REVIEW_COMMENT_BODY_REQUIRED.as_str() =>
            {
                None
            }
            block => block.map(|text| text.as_str()),
        }
    }

    pub fn begin_submit(&mut self) -> Result<String> {
        if self.verdict.is_none() {
            return Err(refused(copy::REVIEW_VERDICT_REQUIRED.as_str()));
        }
        if let Some(reason) = self.block() {
            return Err(refused(reason));
        }
        let body = std::mem::take(&mut self.body);
        self.verdict = None;
        Ok(body)
    }
}

pub(crate) fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
