use std::collections::BTreeSet;

use git_engine::{ReviewDiffFileEvidence, review_commit_pair_present};
use shared_errors::{Error, Result, ReviewCaptureRejection};
use shared_types::{DiffFileStatus, validate_repository_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInventorySnapshot {
    pub repository_id: String,
    pub target_ref: String,
    pub target_tip: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInventoryFence {
    pub base_oid: String,
    pub before: ReviewInventorySnapshot,
    pub after: ReviewInventorySnapshot,
    pub provider_complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ReviewInventorySelection {
    Provider,
    Local { file_count: usize },
}

fn refused(reason: ReviewCaptureRejection) -> Error {
    Error::ReviewCapture { reason }
}

pub fn select_review_inventory(
    fence: &ReviewInventoryFence,
    linked_repository: Option<&str>,
) -> Result<ReviewInventorySelection> {
    if fence.before != fence.after {
        return Err(refused(ReviewCaptureRejection::FenceChangedDuringCapture));
    }
    let incomplete = !fence.provider_complete;
    let Some(path) = linked_repository else {
        return if incomplete {
            Err(refused(ReviewCaptureRejection::LocalRepositoryRequired))
        } else {
            Ok(ReviewInventorySelection::Provider)
        };
    };
    let base_oid = fence.base_oid.as_str();
    let head_oid = fence.before.head_oid.as_str();
    if !review_commit_pair_present(path, base_oid, head_oid)? {
        return if incomplete {
            Err(refused(ReviewCaptureRejection::LocalComparisonUnavailable))
        } else {
            Ok(ReviewInventorySelection::Provider)
        };
    }
    let inventory =
        ReviewDiffFileEvidence::exact_tree_to_tree_review_inventory(path, base_oid, head_oid)?;
    if inventory.is_empty() {
        return Err(refused(ReviewCaptureRejection::LocalComparisonUnavailable));
    }
    let mut paths = BTreeSet::new();
    for file in &inventory {
        let bytes = if file.status == DiffFileStatus::Deleted {
            file.old_path.as_deref()
        } else {
            file.new_path.as_deref().or(file.old_path.as_deref())
        }
        .ok_or_else(|| Error::Validation {
            reason: "local review diff path is absent".to_owned(),
        })?;
        let path = std::str::from_utf8(bytes).map_err(|_| Error::Validation {
            reason: "local review diff path is not UTF-8".to_owned(),
        })?;
        validate_repository_path(path, "local review diff path")?;
        if !paths.insert(path) {
            return Err(Error::Validation {
                reason: "local review diff repeats a path".to_owned(),
            });
        }
    }
    Ok(ReviewInventorySelection::Local { file_count: inventory.len() })
}
