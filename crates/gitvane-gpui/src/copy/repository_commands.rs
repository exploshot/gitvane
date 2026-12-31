use super::{GRAPH_REF_MENU_SWITCH, SWITCH_REPOSITORY};

use crate::model::PushName;

pub fn outcome_unknown(operation: &str) -> String {
    super::outcome_unknown_history(operation)
}

pub fn outcome_unknown_files(operation: &str) -> String {
    super::outcome_unknown_changed_files(operation)
}

pub fn with_hint(label: &str, hint: &str) -> String {
    format!("{label}: {hint}")
}

pub fn push_as(name: PushName, target: &str) -> String {
    match name {
        PushName::Upstream => super::push_to_target(target),
        PushName::New => super::push_publish_as(target),
    }
}

pub fn command_submit(label: &str, remote: Option<&str>) -> String {
    match remote {
        Some(name) => format!("{label} {name}"),
        None => label.to_owned(),
    }
}

pub fn remote_ref(remote: &str, branch: &str) -> String {
    format!("{remote}/{branch}")
}

pub fn remotes_count_label(count: usize) -> String {
    super::remotes_count(count)
}

pub fn pull_upstream(upstream: &str) -> String {
    super::pull_upstream_line(upstream)
}

pub fn pull_previous(oid: &str) -> String {
    super::pull_previous_line(oid)
}

pub fn pull_target(oid: &str) -> String {
    super::pull_fetched_line(oid)
}

pub fn git_exit_reason(exit_code: u8, reason: &impl std::fmt::Display) -> String {
    let reason = reason.to_string();
    if reason.is_empty() { super::git_stopped_silent(exit_code) } else { reason }
}

pub fn sign_in_refused(host: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => super::sign_in_refused_account(host, account),
        None => super::sign_in_refused_line(host),
    }
}

pub fn failed_because(summary: &str, reason: &str) -> String {
    format!("{summary}: {reason}")
}

pub fn remote_failure_detail(remote: &str, error: &impl std::fmt::Display) -> String {
    format!("{remote}: {error}")
}

pub fn fetch_done(remote: &str, updates: usize) -> String {
    super::fetch_done_line(remote, super::fetch_updates(updates))
}

pub fn with_shortcut(label: &str, chord: &str) -> String {
    format!("{label} ({chord})")
}

pub fn repository_switcher_tooltip(name: &str, path: &str) -> String {
    format!("{SWITCH_REPOSITORY}\n{name}\n{}", super::home_relative(path))
}

pub fn branch_switcher_tooltip(label: &str) -> String {
    format!("{GRAPH_REF_MENU_SWITCH}\n{label}")
}

pub fn worktree_choice_tooltip(name: &str, path: &str) -> String {
    format!("{name}\n{}", super::home_relative(path))
}

pub fn rejected_push_count(remote: &str, branch: &str, total: usize, lost: usize) -> String {
    let yours = super::rejected_push_yours(remote, branch, remote_commit_count(total), total);
    let gone = super::rejected_push_lost(remote_commit_count(lost), lost);
    format!("{yours} {gone}")
}

pub fn rejected_push_cut(remote: &str, branch: &str, at_least: usize) -> String {
    let loss = match at_least {
        0 => super::rejected_push_loss_unknown(remote, branch),
        count => {
            super::rejected_push_loss_at_least(remote_commit_count(count), remote, branch, count)
        }
    };
    format!("{loss} {}", super::REJECTED_PUSH_OLDER)
}

fn remote_commit_count(count: usize) -> String {
    let limit = git_engine::PUSH_LOSS_MAX_COMMITS;
    if count > limit { super::commits_over_limit(limit) } else { super::commits_counted(count) }
}

pub fn rejected_push_commit(oid: &str, commit: &shared_types::RemoteOnlyCommit) -> String {
    let author = &commit.author;
    let subject = &commit.subject;
    if commit.would_be_lost {
        super::rejected_push_commit_lost(oid, subject, author)
    } else {
        format!("{oid}  {subject} · {author}")
    }
}

pub fn rejected_push_default_branch(remote: &str, branch: &str) -> String {
    super::rejected_push_default(branch, remote)
}

pub fn rejected_push_protection_unknown(reason: &str) -> String {
    super::rejected_push_unprotected_unknown(reason)
}

pub fn rejected_push_more(total: usize, listed: usize) -> String {
    let limit = git_engine::PUSH_LOSS_MAX_COMMITS;
    if total > limit {
        super::commits_more_over_limit(limit - listed)
    } else {
        super::commits_more(total - listed)
    }
}

pub fn rejected_push_limit(limit: usize) -> String {
    super::rejected_push_listed(limit)
}

pub fn push_locks_unchecked(host: Option<&str>, reason: &str) -> String {
    match host {
        Some(host) => super::push_locks_host(host, reason),
        None => super::push_locks(reason),
    }
}
