use super::{render_table, sanitize};
use shared_types::{
    BranchRef, DeleteRemoteBranchOutcome, FetchOutcome, PullOutcome, PullRefusalReason, PullStatus,
    PushOutcome, PushWarning, TAG_REF_PREFIX,
};

const FETCH_HEADERS: [&str; 3] = ["REF", "OLD", "NEW"];
const NO_UPDATES: &str = "No updates.\n";
const PUSH_TITLE: &str = "Pushed";
const PUSH_HEADERS: [&str; 5] = ["REMOTE", "BRANCH", "LOCAL", "OLD_REMOTE_OID", "REMOTE_OID"];
const NO_REMOTE_OID: &str = "(none)";
const WORKTREE_NOTE_PUSHED: &str = "pushed local ref";
const WORKTREE_NOTE_ON: &str = "; this worktree is on";
const WORKTREE_HINT: &str = "hint: gv push";
const DELETE_TITLE: &str = "Deleted remote branch";
const DELETE_TAG_TITLE: &str = "Deleted remote tag";
const IGNORED_HOOK_WARNING: &str = "was ignored because it's not set as executable";
const LOCKS_UNCHECKED: &str = "could not check locks";
const TRACKING_REF_STALE_WARNING: &str =
    "push succeeded, but the local remote-tracking ref is stale; fetch to refresh it";

pub fn fetch(outcome: &FetchOutcome) -> String {
    let title = format!("Fetched {}", sanitize(&outcome.remote_name));
    if outcome.updates.is_empty() {
        return format!("{title}\n{NO_UPDATES}");
    }
    let rows = outcome
        .updates
        .iter()
        .map(|update| {
            [sanitize(&update.ref_name), sanitize(&update.old_oid), sanitize(&update.new_oid)]
        })
        .collect();
    render_table(&title, FETCH_HEADERS, rows)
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
    }
    if let Some(changes) = &outcome.local_changes {
        lines.push(super::switch::local_changes(changes).trim_end().to_owned());
    }
    format!("{}\n", lines.join("\n"))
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
        None => NO_REMOTE_OID.to_owned(),
    };
    let remote_oid = sanitize(&outcome.remote_oid);
    let row = [
        sanitize(&outcome.remote_name),
        sanitize(&outcome.branch_name),
        sanitize(&outcome.local_oid),
        advertised_oid,
        remote_oid,
    ];
    format!("{}{}", render_table(PUSH_TITLE, PUSH_HEADERS, vec![row]), warnings(&outcome.warnings))
}

pub fn push_worktree_note(
    outcome: &PushOutcome,
    head: &BranchRef,
    source: &str,
    destination: &str,
) -> String {
    let mut note = format!(
        "{WORKTREE_NOTE_PUSHED} {} at {}{WORKTREE_NOTE_ON} {} at {}\n",
        sanitize(source),
        sanitize(&outcome.local_oid),
        sanitize(&head.name),
        sanitize(&head.target_sha)
    );
    let up_to_date = outcome.advertised_remote_oid.as_deref() == Some(outcome.local_oid.as_str());
    if up_to_date && head.target_sha != outcome.local_oid {
        note.push_str(&format!(
            "{WORKTREE_HINT} {} {}:{}\n",
            sanitize(&outcome.remote_name),
            sanitize(&head.name),
            sanitize(destination)
        ));
    }
    note
}

pub fn push_delete(outcome: &DeleteRemoteBranchOutcome) -> String {
    let title = if outcome.branch_name.starts_with(TAG_REF_PREFIX) {
        DELETE_TAG_TITLE
    } else {
        DELETE_TITLE
    };
    format!(
        "{title}\n{}/{} was at {}\n{}",
        sanitize(&outcome.remote_name),
        sanitize(&outcome.branch_name),
        sanitize(&outcome.deleted_remote_oid),
        warnings(&outcome.warnings)
    )
}

pub fn unchecked_locks(items: &[PushWarning]) -> Option<String> {
    items.iter().find_map(|warning| match warning {
        PushWarning::LocksUnchecked { host: Some(host), reason } => {
            Some(format!("{LOCKS_UNCHECKED} on {}: {}", sanitize(host), sanitize(reason)))
        }
        PushWarning::LocksUnchecked { host: None, reason } => {
            Some(format!("{LOCKS_UNCHECKED}: {}", sanitize(reason)))
        }
        PushWarning::IgnoredHook { .. } | PushWarning::TrackingRefStale => None,
    })
}

fn warnings(items: &[PushWarning]) -> String {
    items
        .iter()
        .map(|warning| match warning {
            PushWarning::IgnoredHook { path } => {
                format!("warning: hook '{}' {IGNORED_HOOK_WARNING}\n", sanitize(path))
            }
            PushWarning::TrackingRefStale => format!("warning: {TRACKING_REF_STALE_WARNING}\n"),
            PushWarning::LocksUnchecked { .. } => String::new(),
        })
        .collect::<String>()
}
