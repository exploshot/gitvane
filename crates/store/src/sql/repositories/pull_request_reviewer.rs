use shared_errors::Result;

use crate::engine::{PULL_REQUEST_REVIEWERS, RecordKey, Snapshot, WriteSet};
use crate::sql::records::{PullRequestReviewer, validate_reviewers};
use crate::sql::types::RecordId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewerReplacement {
    pub removed: usize,
    pub inserted: usize,
}

fn reviewers_key(pull_request_id: &RecordId) -> RecordKey {
    RecordKey::new().text(pull_request_id.as_str())
}

pub(crate) fn stage_replace_for_page(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    replacements: &[(RecordId, &[PullRequestReviewer])],
) -> Result<ReviewerReplacement> {
    let mut total = ReviewerReplacement { removed: 0, inserted: 0 };
    for (id, reviewers) in replacements {
        let replaced = stage_replace_for_pull_request(snapshot, writes, id, reviewers)?;
        total.removed += replaced.removed;
        total.inserted += replaced.inserted;
    }
    Ok(total)
}

pub(crate) fn stage_replace_for_pull_request(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    pull_request_id: &RecordId,
    reviewers: &[PullRequestReviewer],
) -> Result<ReviewerReplacement> {
    validate_reviewers(reviewers)?;
    let key = reviewers_key(pull_request_id);
    let removed =
        snapshot.get(&PULL_REQUEST_REVIEWERS, &key)?.map_or(0, |recorded| recorded.value.len());
    if reviewers.is_empty() {
        writes.delete(&PULL_REQUEST_REVIEWERS, &key)?;
    } else {
        writes.put(&PULL_REQUEST_REVIEWERS, &key, &reviewers.to_vec())?;
    }
    Ok(ReviewerReplacement { removed, inserted: reviewers.len() })
}

pub(crate) fn recorded_for_pull_request(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Vec<PullRequestReviewer>> {
    Ok(snapshot
        .get(&PULL_REQUEST_REVIEWERS, &reviewers_key(pull_request_id))?
        .map_or_else(Vec::new, |recorded| recorded.value))
}

pub(crate) fn list_for_pull_request(
    snapshot: &Snapshot,
    pull_request_id: &RecordId,
) -> Result<Vec<PullRequestReviewer>> {
    let mut reviewers = recorded_for_pull_request(snapshot, pull_request_id)?;
    reviewers.sort_by_cached_key(|reviewer| (reviewer.kind.to_string(), reviewer.login.clone()));
    Ok(reviewers)
}
