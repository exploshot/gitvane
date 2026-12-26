use std::sync::Arc;

use gitvane_core::pull_request_snapshots::{SnapshotServiceTarget, execute_snapshot_operation};
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::CommitNode;
use shared_types::outbox::{OutboxEntry, ReplayReport};
use shared_types::pull_request_snapshot::PullRequestSnapshotStatus;
use workspace_runtime::agent_commit_marks::{AgentCommitMarks, enabled_marks};
use workspace_runtime::pull_request_snapshot_remote::{
    PullRequestSnapshotOperation, PullRequestSnapshotResult, PullRequestSnapshotUsage,
    SnapshotEvictionReport, SnapshotSyncReport,
};

use crate::commands::pr::linked_account;
use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;

const PIN_COMMAND: &str = "pr.cache.pin";
const UNPIN_COMMAND: &str = "pr.cache.unpin";
const SNAPSHOT_COMMAND: &str = "pr.cache.ls";
const COMMITS_COMMAND: &str = "pr.cache.commits";
const USAGE_COMMAND: &str = "pr.cache.usage";
const EVICT_COMMAND: &str = "pr.cache.evict";
const SNAPSHOT_SYNC_COMMAND: &str = "pr.cache.sync";
const OUTBOX_LIST_COMMAND: &str = "pr.outbox-list";
const THREAD_OPEN_COMMAND: &str = "pr.thread-open";
const THREAD_POST_BACK_COMMAND: &str = "pr.thread-post-back";
const OUTBOX_TRANSITION_COMMAND: &str = "pr.outbox-transition";
const OUTBOX_FLUSH_COMMAND: &str = "pr.outbox-flush";
const REMOTE_TOKEN_REFUSED: &str =
    "a provider token cannot be sent to a remote host; the host uses its own credentials";
const NOT_PINNED: &str = "pull request is not pinned";
const UNPINNED_TEXT: &str = "pull request unpinned\n";
const ALREADY_UNPINNED_TEXT: &str = "pull request was not pinned\n";
const OFFLINE_AVAILABLE: &str = "available offline";
const OFFLINE_PARTIAL: &str = "partial";
const PINNED_LABEL: &str = "pinned";
const CACHED_LABEL: &str = "cached";
const MISSING_VALUE: &str = "-";
const EVICTED_SUFFIX: &str = "evicted";
const SANDBOXES_REMOVED_LABEL: &str = "review sandboxes removed";

fn manifest_text(status: &PullRequestSnapshotStatus) -> String {
    let manifest = &status.manifest;
    let status = if status.available_offline { OFFLINE_AVAILABLE } else { OFFLINE_PARTIAL };
    let (retention, retention_at) = if manifest.pinned {
        (PINNED_LABEL, manifest.pinned_at)
    } else {
        (CACHED_LABEL, manifest.opened_at)
    };
    let mut text = format!(
        "#{} head {} {retention} {} {status}\n",
        manifest.key.number,
        crate::views::sanitize(&manifest.head_oid),
        retention_at
    );
    for state in &manifest.resources {
        let fetched =
            state.fetched_at.map_or_else(|| MISSING_VALUE.to_owned(), |at| at.to_string());
        let cursor = state
            .cursor
            .as_deref()
            .map_or_else(|| MISSING_VALUE.to_owned(), crate::views::sanitize);
        text.push_str(&format!(
            "{} complete={} fetched={fetched} cursor={cursor}\n",
            state.resource.as_str(),
            state.complete
        ));
    }
    text
}

fn service_target(
    local: &Local,
    store: &Arc<store::SqlStore>,
) -> Result<SnapshotServiceTarget, Failure> {
    Ok(SnapshotServiceTarget {
        scheduler: local.scheduler().clone(),
        app_data_dir: data_dir::app_data_dir()?,
        store: Arc::clone(store),
        open_reviews: Arc::default(),
    })
}

fn outbox_text(entries: &[OutboxEntry]) -> String {
    entries
        .iter()
        .map(|entry| {
            format!(
                "{} {} {}\n",
                crate::views::sanitize(&entry.pull_request_id),
                crate::views::sanitize(&entry.idempotency_key),
                entry.state
            )
        })
        .collect()
}

fn replay_text(report: &ReplayReport) -> String {
    format!(
        "sent {} conflicts {} uncertain {}\n",
        report.sent.len(),
        report.conflicts.len(),
        report.uncertain.len()
    )
}

fn sync_text(report: &SnapshotSyncReport) -> String {
    let synced = report.synced.iter().map(manifest_text);
    let failures = [
        ("failed", &report.failed),
        ("budget enforcement failed", &report.budget_failed),
        ("thread mirror failed", &report.mirror_failed),
        ("fell back to direct", &report.fallback),
    ]
    .into_iter()
    .flat_map(|(label, failures)| {
        failures.iter().map(move |failure| {
            format!("#{} {label} {}\n", failure.number, crate::views::sanitize(&failure.reason))
        })
    });
    synced.chain(failures).collect()
}

fn eviction_text(report: &SnapshotEvictionReport) -> String {
    let mut text: String =
        report.numbers.iter().map(|number| format!("#{number} {EVICTED_SUFFIX}\n")).collect();
    text.push_str(&format!("{SANDBOXES_REMOVED_LABEL} {}\n", report.repositories));
    text
}

fn usage_text(usage: &PullRequestSnapshotUsage) -> String {
    let sandbox = usage.sandbox_bytes.map_or_else(|| MISSING_VALUE.to_owned(), |b| b.to_string());
    format!("store {} sandbox {sandbox}\n", usage.store_bytes)
}

fn pin_output(result: PullRequestSnapshotResult) -> Result<Output, Failure> {
    let PullRequestSnapshotResult::Synced(report) = result else {
        return result_output(result);
    };
    let status = report.synced.first().ok_or_else(|| Error::RecordNotFound {
        table: store::PULL_REQUEST_SNAPSHOT_TABLE,
        detail: NOT_PINNED.to_owned(),
    })?;
    let text = sync_text(&report);
    Output::new(PIN_COMMAND, status, text)
}

fn commits_output(commits: &[CommitNode], marks: &AgentCommitMarks) -> Result<Output, Failure> {
    let text = commits
        .iter()
        .map(|commit| {
            let author = views::sanitize(&commit.author.name);
            let summary = views::sanitize(&commit.summary);
            let run = marks.get(&commit.sha).map(|mark| format!("\trun {}", mark.run_id.to_hex()));
            let time = commit.author.timestamp;
            format!(
                "{}\t{time}\t{author}\t{summary}{}\n",
                commit.sha,
                run.into_iter().collect::<String>()
            )
        })
        .collect();
    Output::new(COMMITS_COMMAND, &commits, text)
}

fn operation_output(
    operation: &PullRequestSnapshotOperation,
    result: PullRequestSnapshotResult,
) -> Result<Output, Failure> {
    match operation {
        PullRequestSnapshotOperation::Pin { .. } => pin_output(result),
        _ => result_output(result),
    }
}

fn result_output(result: PullRequestSnapshotResult) -> Result<Output, Failure> {
    match result {
        PullRequestSnapshotResult::Synced(report) => {
            Output::new(SNAPSHOT_SYNC_COMMAND, &report, sync_text(&report))
        }
        PullRequestSnapshotResult::Unpinned(removed) => {
            let text = if removed { UNPINNED_TEXT } else { ALREADY_UNPINNED_TEXT };
            Output::new(UNPIN_COMMAND, &removed, text.to_owned())
        }
        PullRequestSnapshotResult::Snapshot(status) => {
            let status = status.ok_or_else(|| Error::RecordNotFound {
                table: store::PULL_REQUEST_SNAPSHOT_TABLE,
                detail: NOT_PINNED.to_owned(),
            })?;
            Output::new(SNAPSHOT_COMMAND, &status, manifest_text(&status))
        }
        PullRequestSnapshotResult::Commits(commits) => {
            commits_output(&commits, &Default::default())
        }
        PullRequestSnapshotResult::Evicted(report) => {
            Output::new(EVICT_COMMAND, &report, eviction_text(&report))
        }
        PullRequestSnapshotResult::Usage(usage) => {
            Output::new(USAGE_COMMAND, &usage, usage_text(&usage))
        }
        PullRequestSnapshotResult::OutboxTransitioned(entry) => Output::new(
            OUTBOX_TRANSITION_COMMAND,
            &entry,
            outbox_text(std::slice::from_ref(&entry)),
        ),
        PullRequestSnapshotResult::List(statuses) => {
            Output::new(SNAPSHOT_COMMAND, &statuses, statuses.iter().map(manifest_text).collect())
        }
        PullRequestSnapshotResult::OutboxList(entries) => {
            Output::new(OUTBOX_LIST_COMMAND, &entries, outbox_text(&entries))
        }
        PullRequestSnapshotResult::OutboxFlushed(report) => {
            Output::new(OUTBOX_FLUSH_COMMAND, &report, replay_text(&report))
        }
        PullRequestSnapshotResult::ThreadOpened(local_id) => {
            Output::new(THREAD_OPEN_COMMAND, &local_id, format!("{local_id}\n"))
        }
        PullRequestSnapshotResult::ThreadPostedBack(report) => {
            Output::new(THREAD_POST_BACK_COMMAND, &report, replay_text(&report))
        }
    }
}

pub async fn operate_remote(
    target: &Target,
    operation: PullRequestSnapshotOperation,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    if token.selected() {
        return Err(Error::Validation { reason: REMOTE_TOKEN_REFUSED.to_owned() }.into());
    }
    let result = target.pull_request_snapshot(operation.clone()).await?;
    operation_output(&operation, result)
}

pub async fn operate_local(
    local: &Local,
    store: &Arc<store::SqlStore>,
    operation: PullRequestSnapshotOperation,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let linked = linked_account(store, local).await?;
    let token = token.provider_token(&linked.profile)?;
    let result = execute_snapshot_operation(
        service_target(local, store)?,
        &linked,
        token,
        SpendCaller::Cli,
        operation.clone(),
    )
    .await?;
    match result {
        PullRequestSnapshotResult::Commits(commits) => {
            let marks = enabled_marks(store, local.repository_path()?.to_owned()).await?;
            commits_output(&commits, &marks)
        }
        result => operation_output(&operation, result),
    }
}
