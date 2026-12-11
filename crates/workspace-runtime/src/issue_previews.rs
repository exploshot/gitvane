use shared_errors::{Error, Result};
use shared_types::TrackerIssueOutcome;

const UNEXPECTED_PREVIEW_RESULT: &str = "issue preview operation returned an unexpected result";

#[derive(Debug)]
pub enum TrackerPreviewOperation {
    Lookup {
        repo_path: String,
        connection_id: String,
        issue_id: String,
        request_id: Option<String>,
    },
    Warm {
        repo_path: String,
        connection_id: String,
        issue_ids: Vec<String>,
        request_id: String,
    },
    Refresh {
        repo_path: String,
        connection_id: String,
        issue_id: String,
        request_id: String,
    },
    Sources {
        repo_path: String,
        issue_id: String,
    },
    Cancel {
        request_id: String,
    },
}

#[derive(Debug)]
pub enum TrackerPreviewResult {
    Preview(TrackerIssueOutcome),
    Warmed(Vec<TrackerIssueOutcome>),
    Sourced(Vec<TrackerIssueOutcome>),
    Cancelled,
}

impl TrackerPreviewResult {
    pub fn into_preview(self) -> Result<TrackerIssueOutcome> {
        match self {
            Self::Preview(outcome) => Ok(outcome),
            _ => Err(Error::Validation { reason: UNEXPECTED_PREVIEW_RESULT.to_owned() }),
        }
    }

    pub fn into_warmed(self) -> Result<Vec<TrackerIssueOutcome>> {
        match self {
            Self::Warmed(outcomes) => Ok(outcomes),
            _ => Err(Error::Validation { reason: UNEXPECTED_PREVIEW_RESULT.to_owned() }),
        }
    }

    pub fn into_sourced(self) -> Result<Vec<TrackerIssueOutcome>> {
        match self {
            Self::Sourced(outcomes) => Ok(outcomes),
            _ => Err(Error::Validation { reason: UNEXPECTED_PREVIEW_RESULT.to_owned() }),
        }
    }

    pub fn into_cancelled(self) -> Result<()> {
        match self {
            Self::Cancelled => Ok(()),
            _ => Err(Error::Validation { reason: UNEXPECTED_PREVIEW_RESULT.to_owned() }),
        }
    }
}
