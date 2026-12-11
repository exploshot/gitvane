use std::sync::Arc;

use gitvane_core::cli_provider::{HeadlessConnection, LinkedAccount};
use gitvane_core::pull_request_snapshots::{
    SnapshotSyncTarget, snapshot_key, sync_pull_request_impl,
};
use gitvane_core::snapshot_quota::pull_request_snapshot_usage;
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pull_request_snapshot::PullRequestSnapshotStatus;
use workspace_runtime::pull_request_snapshot::{
    list_pull_request_snapshots, pin_pull_request_snapshot, read_pull_request_snapshot,
    unpin_pull_request_snapshot,
};

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Local;

const PIN_COMMAND: &str = "pr.pin";
const UNPIN_COMMAND: &str = "pr.unpin";
const SNAPSHOT_COMMAND: &str = "pr.snapshot";
const USAGE_COMMAND: &str = "pr.snapshot-usage";
const SNAPSHOT_LIST_COMMAND: &str = "pr.snapshot-list";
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
        manifest.key.number, manifest.head_oid, manifest.pinned_at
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
        key,
        linked.account.id.as_str().to_owned(),
        SystemClock.unix_seconds()?,
    )
    .await?;
    let manifest = sync_pull_request_impl(
        SnapshotSyncTarget {
            scheduler: local.scheduler().clone(),
            app_data_dir: data_dir::app_data_dir()?,
            store: Arc::clone(store),
            connection: Arc::new(connection),
        },
        linked,
        number,
    )
    .await?;
    Output::new(PIN_COMMAND, &manifest, manifest_text(&manifest))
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

pub async fn snapshot(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: Option<u64>,
) -> Result<Output, Failure> {
    match number {
        Some(number) => {
            let manifest =
                read_pull_request_snapshot(store, snapshot_key(linked, store, number).await?)
                    .await?
                    .ok_or_else(|| Error::RecordNotFound {
                        table: store::PULL_REQUEST_SNAPSHOT_TABLE,
                        detail: NOT_PINNED.to_owned(),
                    })?;
            Output::new(SNAPSHOT_COMMAND, &manifest, manifest_text(&manifest))
        }
        None => {
            let manifests = list_pull_request_snapshots(
                store,
                linked.cached_repository(store).await?.id.as_str().to_owned(),
            )
            .await?;
            let text = manifests.iter().map(manifest_text).collect();
            Output::new(SNAPSHOT_LIST_COMMAND, &manifests, text)
        }
    }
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
