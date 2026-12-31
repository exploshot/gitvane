use super::{render_table, sanitize};
use crate::reply::Failure;
use crate::target::PathDisplay;
use shared_types::profile_writer::{ProfilePeerUnknownCause, ProfileWriterState};
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use store::engine::MetricsSnapshot;

const TITLE: &str = "Changes";
const HEADERS: [&str; 3] = ["INDEX", "WORKTREE", "PATH"];
const ON_BRANCH: &str = "On branch";
const DETACHED: &str = "HEAD detached at";
const UNBORN: &str = "No commits yet";
const JUJUTSU: &str = "Jujutsu repository: GitVane only reads it\n";
const CLEAN: &str = "Working tree clean.\n";
const MERGE_READY: &str = "Merge in progress; commit to finish.\n";
pub const RENAME_ARROW: &str = " -> ";
const MERGING: &str = "Merging";
const INTO: &str = "into";
const SOURCE_UNKNOWN: &str = "unknown source";
const TARGET_UNKNOWN: &str = "unknown target";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_BRANCH_PREFIX: &str = "refs/remotes/";
const ENGINE_METRICS_LABEL: &str = "Store engine:";
const BASIS_POINTS_PER_PERCENT: u64 = 100;
const PROFILE_WRITERS: &str = "Profile writers:";
const PROFILE_DAEMON_PEER: &str = "shared with a live daemon";
const PROFILE_UNKNOWN: &str = "peer state unknown";
const CAUSE_UNTRUSTED_RUNTIME: &str = "daemon runtime directory is not private";
const CAUSE_DISCOVERY_OVERFLOW: &str = "too many daemon runtime directories";
const CAUSE_RUNTIME_UNREADABLE: &str = "daemon runtime directory is unreadable";
const CAUSE_SOCKET_UNREADABLE: &str = "daemon socket is unreadable";
const CAUSE_PROBE_TIMED_OUT: &str = "daemon socket probe timed out";

pub fn engine_metrics(metrics: &MetricsSnapshot) -> String {
    let conflicts = metrics.conflict_rate_basis_points();
    format!(
        "{ENGINE_METRICS_LABEL} queue {}, lock wait p50 {}us p99 {}us, durable p50 {}us p99 {}us, conflicts {}.{:02}%\n",
        metrics.queue_depth,
        metrics.lock_wait.p50_micros,
        metrics.lock_wait.p99_micros,
        metrics.enqueue_to_durable.p50_micros,
        metrics.enqueue_to_durable.p99_micros,
        conflicts / BASIS_POINTS_PER_PERCENT,
        conflicts % BASIS_POINTS_PER_PERCENT,
    )
}

pub fn profile_writer(state: ProfileWriterState) -> Option<String> {
    match state {
        ProfileWriterState::Alone => None,
        ProfileWriterState::DaemonPeer => {
            Some(format!("{PROFILE_WRITERS} {PROFILE_DAEMON_PEER}\n"))
        }
        ProfileWriterState::Unknown { cause } => {
            Some(format!("{PROFILE_WRITERS} {PROFILE_UNKNOWN} ({})\n", cause_text(cause)))
        }
    }
}

fn cause_text(cause: ProfilePeerUnknownCause) -> &'static str {
    match cause {
        ProfilePeerUnknownCause::UntrustedRuntime => CAUSE_UNTRUSTED_RUNTIME,
        ProfilePeerUnknownCause::DiscoveryOverflow => CAUSE_DISCOVERY_OVERFLOW,
        ProfilePeerUnknownCause::RuntimeUnreadable => CAUSE_RUNTIME_UNREADABLE,
        ProfilePeerUnknownCause::SocketUnreadable => CAUSE_SOCKET_UNREADABLE,
        ProfilePeerUnknownCause::ProbeTimedOut => CAUSE_PROBE_TIMED_OUT,
    }
}

pub fn render(status: &RepositoryStatus, paths: &PathDisplay) -> Result<String, Failure> {
    let mut output = format!("{}\n", head(status));
    if status.jujutsu {
        output.push_str(JUJUTSU);
    }
    if let Some(merge) = &status.merge_state {
        let source = match &merge.source_ref {
            Some(reference) => branch_name(reference),
            None => SOURCE_UNKNOWN,
        };
        let target = match &status.head {
            Some(head) => head.as_str(),
            None => TARGET_UNKNOWN,
        };
        output.push_str(&format!("{MERGING} {} {INTO} {}\n", sanitize(source), sanitize(target)));
    }
    if status.entries.is_empty() {
        output.push_str(if status.merge_state.is_some() { MERGE_READY } else { CLEAN });
        return Ok(output);
    }
    let rows =
        status.entries.iter().map(|entry| row(entry, paths)).collect::<Result<Vec<_>, _>>()?;
    output.push_str(&render_table(TITLE, HEADERS, rows));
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
    match (&status.head, &status.head_sha, status.detached) {
        (_, Some(sha), true) => format!("{DETACHED} {}", sanitize(sha)),
        (Some(branch), Some(sha), false) => {
            format!("{ON_BRANCH} {} ({})", sanitize(branch), sanitize(sha))
        }
        (Some(branch), None, _) => format!("{ON_BRANCH} {} ({UNBORN})", sanitize(branch)),
        (None, _, _) => UNBORN.to_owned(),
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
