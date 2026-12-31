use super::{PR_FACET_EDIT_REFUSED, PR_FACET_OPEN_QUOTE, PR_FACET_TERM_LIMIT};

use crate::model::{FacetRefusal, PullRequestStateFilter};
pub fn repo_pr_created(ago: &str) -> String {
    super::repo_pr_created_ago(ago)
}
pub fn repo_pr_updated(ago: &str) -> String {
    super::repo_pr_updated_ago(ago)
}

pub fn repo_pr_empty(state: PullRequestStateFilter) -> String {
    match state {
        PullRequestStateFilter::Open => super::REPO_PR_EMPTY_OPEN,
        PullRequestStateFilter::Closed => super::REPO_PR_EMPTY_CLOSED,
        PullRequestStateFilter::Merged => super::REPO_PR_EMPTY_MERGED,
        PullRequestStateFilter::All => super::REPO_PR_EMPTY_ALL,
    }
    .to_owned()
}

pub fn cancelled_checks(count: Option<i64>) -> String {
    match count {
        Some(count @ 1..) => super::repo_pr_cancelled_checks(count),
        Some(_) | None => String::new(),
    }
}

pub fn repo_pr_checks(success: i64, failure: i64, cancelled: Option<i64>, pending: i64) -> String {
    let cancelled = cancelled_checks(cancelled);
    super::repo_pr_check_counts(success, failure, cancelled, pending)
}

pub fn repo_pr_comments(count: i64) -> String {
    super::repo_pr_comment_count(count)
}

pub fn repo_pr_branches(head: Option<&str>, base: &str) -> String {
    match head {
        Some(head) => format!("{head} → {base}"),
        None => super::repo_pr_no_branch(base),
    }
}

pub fn facet_edit_refused(refusal: FacetRefusal) -> ::texts::Text {
    match refusal {
        FacetRefusal::NotEditable => PR_FACET_EDIT_REFUSED,
        FacetRefusal::TermLimit => PR_FACET_TERM_LIMIT,
        FacetRefusal::OpenQuote => PR_FACET_OPEN_QUOTE,
    }
}

pub fn pr_repository_offline_ready(ago: Option<&str>) -> String {
    match ago {
        Some(ago) => super::pr_offline_synced(ago),
        None => super::PR_OFFLINE_READY.to_owned(),
    }
}
pub fn pr_counted_label(label: &str, count: Option<&str>) -> String {
    match count {
        Some(count) => format!("{label} {count}"),
        None => label.to_owned(),
    }
}

pub const PR_VIEW_REVIEW_REQUESTED_QUERY: &str = "review-requested:@me";
pub const PR_VIEW_MY_TEAMS_QUERY: &str = "team-review-requested:@me";
pub const PR_VIEW_MINE_QUERY: &str = "author:@me";
