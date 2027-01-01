use super::{COMMON_REMOVE, HEALTH_REMOVE, HEALTH_REMOVE_SELECTED, STASH_DROP};

use crate::symbols::LIST_SEPARATOR;

const TEAM_DOCUMENTS_LINE_SEPARATOR: &str = "\n";

pub use remove_subject as remove_remote_subject;

pub fn team_documents_rebound(documents: &[String], contested: &[String]) -> String {
    let rebound = (!documents.is_empty())
        .then(|| super::team_documents_rebound_line(documents.join(LIST_SEPARATOR)));
    let kept = (!contested.is_empty())
        .then(|| super::team_documents_contested_line(contested.join(LIST_SEPARATOR)));
    rebound.into_iter().chain(kept).collect::<Vec<_>>().join(TEAM_DOCUMENTS_LINE_SEPARATOR)
}

pub fn subtree_address_user(user: &str) -> String {
    super::management_user(user)
}

pub fn rebind_subject(
    documents: usize,
    trusted_devices: usize,
    unreachable: &[String],
    repository: &str,
) -> String {
    let from = if unreachable.is_empty() {
        super::REBIND_FROM_UNKNOWN.as_str().to_owned()
    } else {
        super::rebind_unreachable(unreachable.join(LIST_SEPARATOR))
    };
    let moved = super::rebind_move(
        super::rebind_documents(documents),
        super::rebind_devices(trusted_devices),
        repository,
    );
    format!("{moved} {from}")
}

pub fn stash_tooltip(message: &str, branch: &str) -> String {
    format!("{message} · {branch}")
}

pub fn checkout_submodule_subject(path: &str, short_oid: &str) -> String {
    format!("{path} \u{2192} {short_oid}")
}

pub fn submodule_state_with_reason(state: &str, reason: &str) -> String {
    format!("{state}: {reason}")
}

pub use remove_subject as remove_submodule_subject;

pub const SUBTREE_PULL: &str = "Pull";

pub fn stash_label(index: usize, message: &str) -> String {
    format!("{}: {message}", super::stash_ref(index))
}

pub fn drop_subject(label: &str) -> String {
    format!("{STASH_DROP} {label}")
}

pub fn remove_subject(path: &str) -> String {
    format!("{COMMON_REMOVE} {path}")
}

pub fn cleanup_recovery_line(path: &str, detail: Option<&str>, recovery: &[String]) -> String {
    let line = match detail {
        Some(detail) => format!("{path}: {detail}"),
        None => path.to_owned(),
    };
    if recovery.is_empty() { line } else { format!("{line} ({})", recovery.join(" ")) }
}

pub fn lease_detail(owner: &str, task_id: &str) -> String {
    format!("{owner} / {task_id}")
}

pub fn remove_branches_subject(count: usize) -> String {
    format!("{HEALTH_REMOVE_SELECTED} ({count})")
}
pub const REMOVE_WORKTREE_WARNING: ::texts::Text = super::DISCARD_WORKTREE_WARNING;
pub const REMOVE_WORKTREE_BRANCH_WARNING: ::texts::Text = super::DISCARD_WORKTREE_BRANCH_WARNING;
pub const REMOVE_BRANCH_WARNING: ::texts::Text = super::DISCARD_BRANCH_WARNING;

pub fn remove_branch_subject(name: &str) -> String {
    format!("{HEALTH_REMOVE} {name}")
}

pub fn dirty_unknown(reason: shared_types::SubmoduleDirtyUnknown) -> String {
    use shared_types::SubmoduleDirtyUnknown as Reason;
    let text = match reason {
        Reason::IndexTooLarge => super::DIRTY_REASON_INDEX,
        Reason::HeadTreeBudgetExhausted => super::DIRTY_REASON_HEAD_TREE,
        Reason::WorktreeBudgetExhausted => super::DIRTY_REASON_WORKTREE,
        Reason::TimeBudgetExhausted => super::DIRTY_REASON_TIME,
        Reason::ContentFiltersUnsupported => super::DIRTY_REASON_FILTERS,
        Reason::ContentBudgetExhausted => super::DIRTY_REASON_CONTENT,
        Reason::FileTooLarge => super::DIRTY_REASON_FILE_SIZE,
        Reason::IgnoreBudgetExhausted => super::DIRTY_REASON_IGNORE,
        Reason::UnsupportedIgnoreRules => super::DIRTY_REASON_IGNORE_RULES,
        Reason::NestedChildOutOfScope => super::DIRTY_REASON_NESTED,
        Reason::FilemodeUnsupported => super::DIRTY_REASON_FILEMODE,
        Reason::PathNotUtf8 => super::DIRTY_REASON_UTF8,
        Reason::PathRefused => super::DIRTY_REASON_REFUSED,
        Reason::ScanFailed => super::DIRTY_REASON_FAILED,
    };
    super::dirty_unknown_line(text)
}

pub fn dirty_counts(modified: u32, staged: u32, untracked: u32) -> String {
    let parts: Vec<String> = [
        (modified > 0).then(|| super::dirty_modified_count(modified)),
        (staged > 0).then(|| super::dirty_staged_count(staged)),
        (untracked > 0).then(|| super::dirty_untracked_count(untracked)),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        return super::COMMON_DIRTY.as_str().to_owned();
    }
    parts.join(LIST_SEPARATOR)
}

pub fn blocker_nested_repository(path: &str, reason: &impl std::fmt::Display) -> String {
    super::blocker_nested_line(path, reason)
}

pub fn consequence_heading(label: &str, count: usize) -> String {
    format!("{label}: {count}")
}

pub fn consequence_commit(oid: &str, summary: &str) -> String {
    format!("{oid} {summary}")
}

pub fn submodules_left(behind: &[String], alone: &[String]) -> Option<::texts::Label> {
    if behind.is_empty() && alone.is_empty() {
        return None;
    }
    let (behind, alone) = (behind.join(", "), alone.join(", "));
    Some(::texts::Label::sentence(move || {
        let parts: Vec<String> = [
            (!behind.is_empty()).then(|| super::submodules_behind(behind.as_str())),
            (!alone.is_empty()).then(|| super::submodules_alone(alone.as_str())),
        ]
        .into_iter()
        .flatten()
        .collect();
        parts.join(". ")
    }))
}
