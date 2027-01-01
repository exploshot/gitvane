use super::{render_table, sanitize};
use crate::copy;
use shared_types::{
    BranchRef, DeleteRemoteBranchOutcome, FetchOutcome, PullOutcome, PullRefusalReason, PullStatus,
    PushOutcome, PushWarning, TAG_REF_PREFIX,
};

pub fn fetch(outcome: &FetchOutcome) -> String {
    let title = copy::transport_fetched(sanitize(&outcome.remote_name));
    let left = not_in_git(&outcome.not_in_git);
    if outcome.updates.is_empty() {
        return format!("{title}\n{}\n{left}", copy::TRANSPORT_NO_UPDATES);
    }
    let rows = outcome
        .updates
        .iter()
        .map(|update| {
            [sanitize(&update.ref_name), sanitize(&update.old_oid), sanitize(&update.new_oid)]
        })
        .collect();
    let headers = [copy::COMMON_REF.as_str(), copy::COMMON_OLD.as_str(), copy::COMMON_NEW.as_str()];
    format!("{}{left}", render_table(&title, headers, rows))
}

fn not_in_git(branches: &[String]) -> String {
    if branches.is_empty() {
        return String::new();
    }
    format!("{}\n", copy::jujutsu_not_in_git(sanitize(&branches.join(", "))))
}

pub fn pull(outcome: &PullOutcome) -> String {
    let mut lines = vec![format!("status: {}", status_word(outcome.status))];
    if let Some(branch) = &outcome.branch_name {
        lines.push(format!("branch: {}", sanitize(branch)));
    }
    if let Some(upstream) = &outcome.upstream_ref {
        lines.push(format!("upstream: {}", sanitize(upstream)));
    }
    if let Some(head) = &outcome.head_oid {
        lines.push(format!("head: {}", sanitize(head)));
    }
    if let Some(reason) = outcome.refusal_reason {
        lines.push(format!("refusal: {}", refusal_word(reason)));
    }
    if let Some(rebase) = &outcome.rebase {
        lines.push(format!("rebase applied steps: {}", rebase.applied_step_count));
        lines.extend(super::rebase::conflicts(rebase).lines().map(str::to_owned));
    }
    if let Some(changes) = &outcome.local_changes {
        lines.push(super::switch::local_changes(changes).trim_end().to_owned());
    }
    format!("{}\n{}", lines.join("\n"), not_in_git(&outcome.not_in_git))
}

fn status_word(status: PullStatus) -> &'static str {
    match status {
        PullStatus::UpToDate => "up_to_date",
        PullStatus::FastForwarded => "fast_forwarded",
        PullStatus::Merged => "merged",
        PullStatus::Rebased => "rebased",
        PullStatus::Paused => "paused",
        PullStatus::Refused => "refused",
        PullStatus::Cancelled => "cancelled",
    }
}

fn refusal_word(reason: PullRefusalReason) -> &'static str {
    match reason {
        PullRefusalReason::MissingUpstream => "missing_upstream",
        PullRefusalReason::UpstreamGone => "upstream_gone",
        PullRefusalReason::DetachedHead => "detached_head",
        PullRefusalReason::DirtyWorktree => "dirty_worktree",
        PullRefusalReason::OperationInProgress => "operation_in_progress",
        PullRefusalReason::Diverged => "diverged",
        PullRefusalReason::HeadChanged => "head_changed",
        PullRefusalReason::RemoteChanged => "remote_changed",
        PullRefusalReason::UnrelatedHistories => "unrelated_histories",
    }
}

pub fn push(outcome: &PushOutcome) -> String {
    let advertised_oid = match &outcome.advertised_remote_oid {
        Some(oid) => sanitize(oid),
        None => copy::COMMON_NONE.to_owned(),
    };
    let remote_oid = sanitize(&outcome.remote_oid);
    let row = [
        sanitize(&outcome.remote_name),
        sanitize(&outcome.branch_name),
        sanitize(&outcome.local_oid),
        advertised_oid,
        remote_oid,
    ];
    let headers = [
        copy::COMMON_REMOTE_HEADER.as_str(),
        copy::COMMON_BRANCH_HEADER.as_str(),
        copy::TRANSPORT_HEADER_LOCAL.as_str(),
        copy::TRANSPORT_HEADER_OLD_REMOTE_OID.as_str(),
        copy::TRANSPORT_HEADER_REMOTE_OID.as_str(),
    ];
    let table = render_table(&copy::COMMON_PUSHED, headers, vec![row]);
    format!("{table}{}", warnings(&outcome.warnings))
}

pub fn push_worktree_note(
    outcome: &PushOutcome,
    head: &BranchRef,
    source: &str,
    destination: &str,
) -> String {
    let mut note = format!(
        "{}\n",
        copy::transport_worktree_note(
            sanitize(source),
            sanitize(&outcome.local_oid),
            sanitize(&head.name),
            sanitize(&head.target_sha)
        )
    );
    let up_to_date = outcome.advertised_remote_oid.as_deref() == Some(outcome.local_oid.as_str());
    if up_to_date && head.target_sha != outcome.local_oid {
        note.push_str(&format!(
            "{}\n",
            copy::transport_worktree_hint(
                sanitize(&outcome.remote_name),
                sanitize(&head.name),
                sanitize(destination)
            )
        ));
    }
    note
}

pub fn push_delete(outcome: &DeleteRemoteBranchOutcome) -> String {
    let title = if outcome.branch_name.starts_with(TAG_REF_PREFIX) {
        copy::TRANSPORT_DELETED_TAG
    } else {
        copy::TRANSPORT_DELETED_BRANCH
    };
    format!(
        "{title}\n{}\n{}",
        copy::transport_was_at(
            sanitize(&outcome.remote_name),
            sanitize(&outcome.branch_name),
            sanitize(&outcome.deleted_remote_oid)
        ),
        warnings(&outcome.warnings)
    )
}

pub fn unchecked_locks(items: &[PushWarning]) -> Option<String> {
    items.iter().find_map(|warning| match warning {
        PushWarning::LocksUnchecked { host, reason } => {
            Some(sanitize(&texts::outcomes::locks_unchecked(host.as_deref(), reason)))
        }
        PushWarning::IgnoredHook { .. }
        | PushWarning::TrackingRefStale
        | PushWarning::BranchesNotInGit { .. } => None,
    })
}

fn warnings(items: &[PushWarning]) -> String {
    items
        .iter()
        .map(|warning| match warning {
            PushWarning::IgnoredHook { path } => {
                format!("{}\n", copy::transport_ignored_hook(sanitize(path)))
            }
            PushWarning::BranchesNotInGit { branches } => not_in_git(branches),
            PushWarning::TrackingRefStale => {
                format!("{}\n", copy::TRANSPORT_TRACKING_STALE)
            }
            PushWarning::LocksUnchecked { .. } => String::new(),
        })
        .collect::<String>()
}
