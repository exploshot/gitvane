use shared_errors::{Error, Result};
use shared_types::provider::ProviderReviewAction;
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

pub fn body_block(verdict: ReviewVerdict, body: &str) -> Option<&'static str> {
    if body.len() > MAX_REVIEW_BODY_BYTES {
        Some(copy::REVIEW_BODY_TOO_LONG)
    } else if verdict == ReviewVerdict::Comment && body.trim().is_empty() {
        Some(copy::REVIEW_COMMENT_BODY_REQUIRED)
    } else {
        None
    }
}

#[derive(Debug, Default)]
pub struct ReviewForm {
    verdict: Option<ReviewVerdict>,
    body: String,
    submitting: bool,
    summary_optional: bool,
}

impl ReviewForm {
    pub fn open(&mut self, verdict: ReviewVerdict) {
        if !self.submitting {
            self.verdict = Some(verdict);
            self.body.clear();
        }
    }

    pub fn close(&mut self) {
        if !self.submitting {
            self.verdict = None;
            self.body.clear();
        }
    }

    pub fn verdict(&self) -> Option<ReviewVerdict> {
        self.verdict
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn submitting(&self) -> bool {
        self.submitting
    }

    pub fn set_body(&mut self, body: String) {
        self.body = body;
    }

    pub fn set_summary_optional(&mut self, optional: bool) {
        self.summary_optional = optional;
    }

    pub fn block(&self) -> Option<&'static str> {
        let verdict = self.verdict?;
        match body_block(verdict, &self.body) {
            Some(copy::REVIEW_COMMENT_BODY_REQUIRED) if self.summary_optional => None,
            block => block,
        }
    }

    pub fn begin_submit(&mut self) -> Result<String> {
        if self.verdict.is_none() {
            return Err(refused(copy::REVIEW_VERDICT_REQUIRED));
        }
        if self.submitting {
            return Err(refused(copy::REVIEW_SUBMIT_IN_PROGRESS));
        }
        if let Some(reason) = self.block() {
            return Err(refused(reason));
        }
        self.submitting = true;
        Ok(self.body.clone())
    }

    pub fn finish_submit(&mut self, confirmed: bool) {
        self.submitting = false;
        if confirmed {
            self.verdict = None;
            self.body.clear();
        }
    }
}

pub(crate) fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
