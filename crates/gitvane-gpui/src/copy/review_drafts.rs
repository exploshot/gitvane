use super::diff_thread_range;

pub use gitvane_core::review_drafts::{
    REVIEW_DRAFT_APPROVAL_ON_FILE, REVIEW_DRAFT_BASE_UNFETCHED, REVIEW_DRAFT_COMMIT_GONE,
    REVIEW_DRAFT_HEAD_MOVED, REVIEW_DRAFT_LINE_INVALID, REVIEW_DRAFT_LOCKED,
    REVIEW_DRAFT_STALE_UNDECIDED,
};
pub fn review_pending_count(count: usize) -> String {
    super::review_pending_comments(count)
}

pub fn review_pending_location<T: std::fmt::Display + PartialOrd>(
    path: &str,
    first: T,
    last: T,
) -> String {
    if first < last {
        format!("{path} {}", diff_thread_range(first, last))
    } else {
        format!("{path}:{last}")
    }
}

const LOST_CHOICES_NAMED: usize = 3;

pub fn conflict_choices_lost(paths: &[String]) -> String {
    let named = paths.len().min(LOST_CHOICES_NAMED);
    let mut names = paths[..named].join(", ");
    if paths.len() > named {
        names = super::review_names_and_more(names, paths.len() - named);
    }
    super::review_choices_lost(names, paths.len())
}
