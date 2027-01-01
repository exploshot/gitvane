use super::{render_table, sanitize};
use crate::copy;
use crate::reply::Failure;
use crate::target::PathDisplay;
use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use store::engine::MetricsSnapshot;
use texts::Text;

pub const RENAME_ARROW: &str = " -> ";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_BRANCH_PREFIX: &str = "refs/remotes/";
const BASIS_POINTS_PER_PERCENT: u64 = 100;

pub fn engine_metrics(metrics: &MetricsSnapshot) -> String {
    let conflicts = metrics.conflict_rate_basis_points();
    let percent = format!(
        "{}.{:02}",
        conflicts / BASIS_POINTS_PER_PERCENT,
        conflicts % BASIS_POINTS_PER_PERCENT,
    );
    let line = copy::store_metrics_line(
        metrics.queue_depth,
        metrics.lock_wait.p50_micros,
        metrics.lock_wait.p99_micros,
        metrics.enqueue_to_durable.p50_micros,
        metrics.enqueue_to_durable.p99_micros,
        percent,
    );
    format!("{line}\n")
}

pub fn profile_writer(state: ProfileWriterState) -> Option<String> {
    match state {
        ProfileWriterState::Alone => None,
        ProfileWriterState::DaemonPeer => Some(format!("{}\n", copy::STATUS_WRITERS_DAEMON)),
        ProfileWriterState::Unknown { cause } => {
            Some(format!("{}\n", copy::status_writers_unknown(cause_text(cause))))
        }
    }
}

fn cause_text(cause: ProfilePeerUnknownCause) -> Text {
    match cause {
        ProfilePeerUnknownCause::UntrustedRuntime => copy::WRITER_UNTRUSTED_RUNTIME,
        ProfilePeerUnknownCause::DiscoveryOverflow => copy::WRITER_DISCOVERY_OVERFLOW,
        ProfilePeerUnknownCause::RuntimeUnreadable => copy::WRITER_RUNTIME_UNREADABLE,
        ProfilePeerUnknownCause::SocketUnreadable => copy::WRITER_SOCKET_UNREADABLE,
        ProfilePeerUnknownCause::ProbeTimedOut => copy::WRITER_PROBE_TIMED_OUT,
    }
}

pub fn render(status: &RepositoryStatus, paths: &PathDisplay) -> Result<String, Failure> {
    let mut output = format!("{}\n", head(status));
    if let Some(merge) = &status.merge_state {
        let source = match &merge.source_ref {
            Some(reference) => branch_name(reference),
            None => &copy::STATUS_UNKNOWN_SOURCE,
        };
        let target = match &status.head {
            Some(head) => head.as_str(),
            None => &copy::STATUS_UNKNOWN_TARGET,
        };
        let merging = copy::status_merging(sanitize(source), sanitize(target));
        output.push_str(&format!("{merging}\n"));
    }
    if status.entries.is_empty() {
        let note = if status.merge_state.is_some() {
            copy::STATUS_MERGE_READY
        } else {
            copy::STATUS_CLEAN
        };
        output.push_str(&format!("{note}\n"));
        return Ok(output);
    }
    let rows =
        status.entries.iter().map(|entry| row(entry, paths)).collect::<Result<Vec<_>, _>>()?;
    let headers = [
        copy::COMMON_INDEX.as_str(),
        copy::COMMON_WORKTREE.as_str(),
        copy::COMMON_PATH_HEADER.as_str(),
    ];
    output.push_str(&render_table(&copy::COMMON_CHANGES, headers, rows));
    let untracked = |entry: &StatusEntry| entry.worktree_status == WorkingTreeStatus::Untracked;
    if status.jujutsu && status.entries.iter().any(untracked) {
        output.push_str(&format!("{}\n", copy::JUJUTSU_STAYS_OUT));
    }
    Ok(output)
}

fn branch_name(reference: &str) -> &str {
    if let Some(name) = reference.strip_prefix(LOCAL_BRANCH_PREFIX) {
        name
    } else if let Some(name) = reference.strip_prefix(REMOTE_BRANCH_PREFIX) {
        name
    } else {
        reference
    }
}

fn head(status: &RepositoryStatus) -> String {
    if let Some(sha) = status.head_sha.as_deref().filter(|_| status.jujutsu) {
        return copy::status_jujutsu(sanitize(sha));
    }
    match (&status.head, &status.head_sha, status.detached) {
        (_, Some(sha), true) => copy::status_detached(sanitize(sha)),
        (Some(branch), Some(sha), false) => copy::status_on_branch(sanitize(branch), sanitize(sha)),
        (Some(branch), None, _) => copy::status_unborn_branch(sanitize(branch)),
        (None, _, _) => copy::COMMON_NO_COMMITS_YET.to_owned(),
    }
}

fn row(entry: &StatusEntry, paths: &PathDisplay) -> Result<[String; 3], Failure> {
    let path = match &entry.orig_path {
        Some(original) => format!(
            "{}{RENAME_ARROW}{}",
            sanitize(&paths.path(original)?),
            sanitize(&paths.path(&entry.path)?)
        ),
        None => sanitize(&paths.path(&entry.path)?),
    };
    Ok([letter(entry.index_status).to_owned(), letter(entry.worktree_status).to_owned(), path])
}

pub fn letter(status: WorkingTreeStatus) -> &'static str {
    match status {
        WorkingTreeStatus::Unmodified => "-",
        WorkingTreeStatus::Modified => "M",
        WorkingTreeStatus::Added => "A",
        WorkingTreeStatus::Deleted => "D",
        WorkingTreeStatus::Renamed => "R",
        WorkingTreeStatus::Copied => "C",
        WorkingTreeStatus::Untracked => "?",
        WorkingTreeStatus::Ignored => "!",
        WorkingTreeStatus::Conflicted => "U",
        WorkingTreeStatus::TypeChanged => "T",
    }
}
