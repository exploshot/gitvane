use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderReviewAction};
use shared_types::pull_request_ipc::PrReviewDecision;
use shared_types::review_draft_ipc::ReviewDraftVerdictDto;

use crate::copy;

pub const MAX_REVIEW_BODY_BYTES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    Comment,
    Approve,
    RequestChanges,
}

impl ReviewVerdict {
    pub const ALL: [Self; 3] = [Self::Comment, Self::Approve, Self::RequestChanges];

    pub fn action(self) -> ProviderReviewAction {
        match self {
            Self::Comment => ProviderReviewAction::Comment,
            Self::Approve => ProviderReviewAction::Approve,
            Self::RequestChanges => ProviderReviewAction::RequestChanges,
        }
    }

    pub fn decision(self) -> Option<PrReviewDecision> {
        match self {
            Self::Comment => None,
            Self::Approve => Some(PrReviewDecision::Approved),
            Self::RequestChanges => Some(PrReviewDecision::ChangesRequested),
        }
    }

    pub fn draft_verdict(self) -> ReviewDraftVerdictDto {
        match self {
            Self::Comment => ReviewDraftVerdictDto::Commented,
            Self::Approve => ReviewDraftVerdictDto::Approved,
            Self::RequestChanges => ReviewDraftVerdictDto::ChangesRequested,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Comment => copy::REVIEW_VERDICT_COMMENT,
            Self::Approve => copy::REVIEW_VERDICT_APPROVE,
            Self::RequestChanges => copy::REVIEW_VERDICT_REQUEST_CHANGES,
        }
    }

    pub fn dialog_title(self) -> &'static str {
        match self {
            Self::Comment => copy::REVIEW_DIALOG_COMMENT,
            Self::Approve => copy::REVIEW_DIALOG_APPROVE,
            Self::RequestChanges => copy::REVIEW_DIALOG_REQUEST_CHANGES,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Approve => "approve",
            Self::RequestChanges => "request-changes",
        }
    }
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
        self.body.clear();
    }

    pub fn close(&mut self) {
        self.verdict = None;
        self.body.clear();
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
        let body = std::mem::take(&mut self.body);
        self.verdict = None;
        Ok(body)
    }
}

pub(crate) fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
