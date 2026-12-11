use std::sync::Arc;

use gitvane_core::cli_provider::{HeadlessConnection, LinkedAccount};
use gitvane_core::pull_request_snapshots::{
    SnapshotServiceTarget, SnapshotSyncTarget, execute_snapshot_operation, snapshot_key,
    sync_pull_request_impl,
};
use gitvane_core::snapshot_quota::pull_request_snapshot_usage;
use gitvane_core::team_thread_post_back::{open_local_thread, post_back_local_thread};
use providers::contract::time::{Clock, SystemClock};
use providers::transport::SpendCaller;
use shared_errors::{Error, ErrorClass};
use shared_types::outbox::{OutboxEntry, ReplayReport};
use shared_types::pull_request_snapshot::PullRequestSnapshotStatus;
use workspace_runtime::pull_request_snapshot::{
    pin_pull_request_snapshot, read_pull_request_snapshot, unpin_pull_request_snapshot,
};
use workspace_runtime::pull_request_snapshot_remote::{
    PullRequestSnapshotOperation, PullRequestSnapshotResult, SnapshotSyncReport,
};

use crate::commands::pr::linked_account;
use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};

const PIN_COMMAND: &str = "pr.pin";
const UNPIN_COMMAND: &str = "pr.unpin";
const SNAPSHOT_COMMAND: &str = "pr.snapshot";
const USAGE_COMMAND: &str = "pr.snapshot-usage";
const SNAPSHOT_LIST_COMMAND: &str = "pr.snapshot-list";
const SNAPSHOT_SYNC_COMMAND: &str = "pr.snapshot-sync";
const OUTBOX_LIST_COMMAND: &str = "pr.outbox-list";
const THREAD_OPEN_COMMAND: &str = "pr.thread-open";
const THREAD_POST_BACK_COMMAND: &str = "pr.thread-post-back";
const OUTBOX_FLUSH_COMMAND: &str = "pr.outbox-flush";
const REMOTE_TOKEN_REFUSED: &str =
    "a provider token cannot be sent to a remote host; the host uses its own credentials";
const SYNC_FAILED: &str = "pull request snapshot sync failed for";
const NOT_PINNED: &str = "pull request is not pinned";
const UNPINNED_TEXT: &str = "pull request unpinned\n";
const ALREADY_UNPINNED_TEXT: &str = "pull request was not pinned\n";
const OFFLINE_AVAILABLE: &str = "available offline";
const OFFLINE_PARTIAL: &str = "partial";
const MISSING_VALUE: &str = "-";

fn manifest_text(status: &PullRequestSnapshotStatus) -> String {
    let manifest = &status.manifest;
    let status = if status.available_offline { OFFLINE_AVAILABLE } else { OFFLINE_PARTIAL };
    let mut text = format!(
        "#{} head {} pinned {} {status}\n",
        manifest.key.number,
        crate::views::sanitize(&manifest.head_oid),
        manifest.pinned_at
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

pub async fn pin(
    local: &Local,
    store: &Arc<store::SqlStore>,
    linked: &LinkedAccount,
    connection: HeadlessConnection,
    number: u64,
) -> Result<Output, Failure> {
    let key = snapshot_key(linked, store, number).await?;
    pin_pull_request_snapshot(
        store,
        key.clone(),
        linked.account.id.as_str().to_owned(),
        SystemClock.unix_seconds()?,
    )
    .await?;
    let synced = sync_pull_request_impl(
        SnapshotSyncTarget {
            scheduler: local.scheduler().clone(),
            app_data_dir: data_dir::app_data_dir()?,
            store: Arc::clone(store),
            connection: Arc::new(connection),
        },
        key,
    )
    .await?;
    let mut text = manifest_text(&synced.status);
    if let Some(reason) = &synced.mirror_failure {
        text.push_str(&format!("thread mirror failed {}\n", crate::views::sanitize(reason)));
    }
    Output::new(PIN_COMMAND, &synced.status, text)
}

fn service_target(
    local: &Local,
    store: &Arc<store::SqlStore>,
) -> Result<SnapshotServiceTarget, Failure> {
    Ok(SnapshotServiceTarget {
        scheduler: local.scheduler().clone(),
        app_data_dir: data_dir::app_data_dir()?,
        store: Arc::clone(store),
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
    let failed = report.failed.iter().map(|failure| {
        format!("#{} failed {}\n", failure.number, crate::views::sanitize(&failure.reason))
    });
    let mirror_failed = report.mirror_failed.iter().map(|failure| {
        format!(
            "#{} thread mirror failed {}\n",
            failure.number,
            crate::views::sanitize(&failure.reason)
        )
    });
    synced.chain(failed).chain(mirror_failed).collect()
}

fn result_output(result: PullRequestSnapshotResult) -> Result<Output, Failure> {
    match result {
        PullRequestSnapshotResult::Synced(report) => {
            let text = sync_text(&report);
            let output = Output::new(SNAPSHOT_SYNC_COMMAND, &report, text.clone())?;
            match report.failed.first() {
                None => Ok(output),
                Some(failure) => Ok(output
                    .with_exit_status(crate::reply::exit_code(ErrorClass::Internal))
                    .with_partial_failure(Failure::PartialActions {
                        source: Box::new(
                            Error::Validation {
                                reason: format!("{SYNC_FAILED} #{}", failure.number),
                            }
                            .into(),
                        ),
                        actions: text,
                    })),
            }
        }
        PullRequestSnapshotResult::List(statuses) => Output::new(
            SNAPSHOT_LIST_COMMAND,
            &statuses,
            statuses.iter().map(manifest_text).collect(),
        ),
        PullRequestSnapshotResult::OutboxList(entries) => {
            Output::new(OUTBOX_LIST_COMMAND, &entries, outbox_text(&entries))
        }
        PullRequestSnapshotResult::OutboxFlushed(report) => {
            Output::new(OUTBOX_FLUSH_COMMAND, &report, replay_text(&report))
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
    result_output(target.pull_request_snapshot(operation).await?)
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
        operation,
    )
    .await?;
    result_output(result)
}

pub async fn unpin(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<Output, Failure> {
    let removed =
        unpin_pull_request_snapshot(store, snapshot_key(linked, store, number).await?).await?;
    let text = if removed { UNPINNED_TEXT } else { ALREADY_UNPINNED_TEXT };
    Output::new(UNPIN_COMMAND, &removed, text.to_owned())
}

pub async fn thread_open(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
    path: String,
    line: u64,
    body: String,
) -> Result<Output, Failure> {
    let local_id = open_local_thread(store, linked, number, path, line, body).await?;
    Output::new(THREAD_OPEN_COMMAND, &local_id, format!("{local_id}\n"))
}

pub async fn thread_post_back(
    store: &Arc<store::SqlStore>,
    linked: &LinkedAccount,
    number: u64,
    local_id: &str,
) -> Result<Output, Failure> {
    let report =
        post_back_local_thread(Arc::clone(store), linked, SpendCaller::Cli, number, local_id)
            .await?;
    Output::new(THREAD_POST_BACK_COMMAND, &report, replay_text(&report))
}

pub async fn snapshot(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<Output, Failure> {
    let manifest = read_pull_request_snapshot(store, snapshot_key(linked, store, number).await?)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PULL_REQUEST_SNAPSHOT_TABLE,
            detail: NOT_PINNED.to_owned(),
        })?;
    Output::new(SNAPSHOT_COMMAND, &manifest, manifest_text(&manifest))
}

pub async fn usage(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<Output, Failure> {
    let usage = pull_request_snapshot_usage(
        store,
        data_dir::app_data_dir()?,
        snapshot_key(linked, store, number).await?,
    )
    .await?
    .ok_or_else(|| Error::RecordNotFound {
        table: store::PULL_REQUEST_SNAPSHOT_TABLE,
        detail: NOT_PINNED.to_owned(),
    })?;
    let sandbox = usage.sandbox_bytes.map_or_else(|| MISSING_VALUE.to_owned(), |b| b.to_string());
    let text = format!("store {} sandbox {sandbox}\n", usage.store_bytes);
    Output::new(USAGE_COMMAND, &usage, text)
}
