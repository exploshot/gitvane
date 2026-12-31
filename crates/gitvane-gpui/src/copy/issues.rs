use super::{ISSUE_MORE_NOT_SHOWN, JIRA_QUEUE_AUTO_OFF, JIRA_QUEUE_AUTO_ON};

use crate::symbols::DETAIL_SEPARATOR;
use shared_types::jira_outbox::JiraEntryError;

pub fn issues_filtered_detail(total: usize) -> String {
    super::issues_hidden_count(total)
}

pub fn issue_branch_base(branch: &str, trunk: Option<&str>, current: Option<&str>) -> String {
    let current = match current {
        Some(current) => current,
        None => super::ISSUE_BRANCH_DETACHED.as_str(),
    };
    match trunk {
        Some(trunk) => super::issue_branch_from_trunk(branch, trunk, current),
        None => super::issue_branch_from_checkout(branch, current),
    }
}

pub fn issue_branch_created(branch: &str, repository: &str) -> String {
    super::issue_branch_created_line(branch, repository)
}

pub fn and_more_not_shown(shown: &str) -> String {
    format!("{shown}, {ISSUE_MORE_NOT_SHOWN}")
}

pub fn issue_comment_line(author: Option<&str>, body: &str) -> String {
    match author {
        Some(author) => format!("{author}{}{body}", DETAIL_SEPARATOR),
        None => body.to_owned(),
    }
}

pub fn issue_linked_line(link_type: &str, id: &str, summary: &str) -> String {
    format!("{link_type} {id}{}{summary}", DETAIL_SEPARATOR)
}

pub fn issue_relation(relation: &str, count: usize) -> String {
    let mut letters = relation.chars();
    let first: String = letters.next().into_iter().flat_map(char::to_uppercase).collect();
    format!("{first}{}{}{count}", letters.as_str(), DETAIL_SEPARATOR)
}

pub fn provider_card_checks(
    success: i64,
    failure: i64,
    cancelled: i64,
    neutral: i64,
    pending: i64,
) -> String {
    let cancelled = super::cancelled_checks(Some(cancelled));
    super::provider_card_check_counts(success, failure, cancelled, neutral, pending)
}

pub fn issue_source_label(connection: &str, project: &str) -> String {
    format!("{connection}{}{project}", DETAIL_SEPARATOR)
}

pub fn issue_source_chosen(label: &str) -> String {
    format!("\u{2713} {label}")
}

pub fn provider_card_link(id: &str, title: &str) -> String {
    format!("{id}{}{title}", DETAIL_SEPARATOR)
}

pub const TRIAGE_KEY_LIST: &[::texts::Text] = &[
    super::TRIAGE_KEY_LIST_0,
    super::TRIAGE_KEY_LIST_1,
    super::TRIAGE_KEY_LIST_2,
    super::TRIAGE_KEY_LIST_3,
];

pub const TRIAGE_FILTER_NAMES: [::texts::Text; 7] = [
    super::TRIAGE_FILTER_NAMES_0,
    super::TRIAGE_FILTER_NAMES_1,
    super::TRIAGE_FILTER_NAMES_2,
    super::TRIAGE_FILTER_NAMES_3,
    super::TRIAGE_FILTER_NAMES_4,
    super::TRIAGE_FILTER_NAMES_5,
    super::TRIAGE_FILTER_NAMES_6,
];

pub fn jira_field_label(kind: shared_types::JiraFieldKind) -> &'static str {
    match kind {
        shared_types::JiraFieldKind::Parent => "Parent",
        shared_types::JiraFieldKind::Components => super::JIRA_FIELD_COMPONENTS.as_str(),
        shared_types::JiraFieldKind::FixVersions => super::JIRA_FIELD_FIX_VERSIONS.as_str(),
        shared_types::JiraFieldKind::Sprint => "Sprint",
        shared_types::JiraFieldKind::OriginalEstimate => super::JIRA_FIELD_ESTIMATE.as_str(),
        shared_types::JiraFieldKind::TimeTracking => super::JIRA_FIELD_TIME_TRACKING.as_str(),
    }
}

pub fn triage_pr(number: u64, title: &str) -> String {
    format!("#{number}  {title}")
}

pub fn jira_queue_title(count: usize, attention: usize, automatic: bool) -> String {
    let mode = if automatic { JIRA_QUEUE_AUTO_ON } else { JIRA_QUEUE_AUTO_OFF };
    if attention > 0 {
        super::jira_queue_pending_review(count, super::jira_queue_review(attention), mode)
    } else {
        super::jira_queue_pending_count(count, mode)
    }
}
pub fn jira_entry_failure(key: &str, error: JiraEntryError) -> String {
    let reason = match error {
        JiraEntryError::InvalidEdit => super::JIRA_FAILURE_INVALID.as_str(),
        JiraEntryError::Interrupted => super::JIRA_FAILURE_INTERRUPTED.as_str(),
        JiraEntryError::CheckFailed => super::JIRA_FAILURE_CHECK.as_str(),
        JiraEntryError::PreviewUnavailable => super::JIRA_FAILURE_PREVIEW.as_str(),
        JiraEntryError::Rejected => super::JIRA_FAILURE_REJECTED.as_str(),
        JiraEntryError::Unconfirmed => super::JIRA_FAILURE_UNCONFIRMED.as_str(),
        JiraEntryError::TransitionUnavailable => super::JIRA_FAILURE_TRANSITION.as_str(),
        JiraEntryError::FieldChanged => super::JIRA_FAILURE_CHANGED.as_str(),
    };
    format!("{key}  ·  {reason}")
}
pub fn jira_edit_title(key: &str, field: &str, value: &str) -> String {
    format!("{key}  ·  {field}  →  {value}")
}

pub fn triage_limit(limit: usize) -> String {
    format!("Limit {limit} · L")
}
pub fn triage_more(next: usize) -> String {
    super::triage_increase(next)
}
pub fn triage_limited(loaded: usize) -> String {
    super::triage_limited_count(loaded)
}
