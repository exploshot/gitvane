use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};

use shared_errors::{Error, Result};
use shared_types::{CommitRange, GraphCursor, GraphPage, GraphSeedFilter, HistoryIndexStatus};
use tokio::sync::watch;

use crate::reads::{ReadOperation, ReadResult};

pub const REVEAL_WINDOW_ROWS: u32 = 128;
pub const REVEAL_LEAD_ROWS: u64 = 32;
pub const INDEX_PROGRESS_FALLBACK: Duration = Duration::from_millis(100);
pub const INDEX_REOPEN_LIMIT: u32 = 3;
pub const INDEX_SETTLE_DEADLINE: Duration = Duration::from_secs(120);

const STARTUP_TARGET: &str = "gitvane::startup";
const FIRST_RANGE_DECISION_EVENT: &str = "history_first_range_decision";
const MILLIS_PER_SECOND: f64 = 1000.0;
const WINDOW_MISSES_COMMIT: &str = "history window does not contain the revealed commit";
const WINDOW_LAYOUT_MISMATCH: &str = "history window layout does not match its commits";
const INDEX_NOT_SETTLED: &str = "history index did not settle before the deadline";
const CURSOR_POSITION_INVALID: &str = "history cursor position is not a row number";

pub type IndexChanges = Option<watch::Receiver<HashMap<String, u64>>>;

async fn index_moved(changes: &mut IndexChanges) {
    let fallback = tokio::time::sleep(INDEX_PROGRESS_FALLBACK);
    match changes {
        Some(changes) => tokio::select! {
            Ok(()) = changes.changed() => {}
            () = fallback => {}
        },
        None => fallback.await,
    }
}

#[derive(Debug)]
pub enum RevealOutcome {
    Window(CommitRange),
    Unreachable,
}

pub fn window_start(position: u64) -> u64 {
    position.saturating_sub(REVEAL_LEAD_ROWS)
}

pub async fn open_index<R, F>(read: &R, seed_filter: Option<&GraphSeedFilter>) -> Result<String>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::CommitIndexStatus {
        seed_filter: seed_filter.cloned(),
        retry_failed: false,
    })
    .await?
    .into_commit_index_status()
    .map(|status| status.snapshot)
}

async fn at_snapshot<R, F, T, S, G>(
    read: &R,
    known: Option<&str>,
    seed_filter: Option<&GraphSeedFilter>,
    step: S,
) -> Result<T>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
    S: Fn(String) -> G,
    G: Future<Output = Result<T>>,
{
    let mut snapshot = match known {
        Some(known) => known.to_owned(),
        None => open_index(read, seed_filter).await?,
    };
    let mut reopens = 0;
    loop {
        match step(snapshot.clone()).await {
            Err(Error::Validation { .. } | Error::HistorySnapshotExpired)
                if reopens < INDEX_REOPEN_LIMIT =>
            {
                reopens += 1;
                snapshot = open_index(read, seed_filter).await?;
            }
            outcome => return outcome,
        }
    }
}

async fn wait_indexed<R, F>(
    read: &R,
    changes: &IndexChanges,
    snapshot: &str,
    rows: u64,
) -> Result<HistoryIndexStatus>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let deadline = tokio::time::Instant::now() + INDEX_SETTLE_DEADLINE;
    let waiting = Instant::now();
    let mut changes = changes.clone();
    loop {
        let progress = read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await?
            .into_commit_index_progress()?;
        if progress.is_complete || progress.indexed_count >= rows {
            tracing::event!(
                target: STARTUP_TARGET,
                tracing::Level::INFO,
                event = FIRST_RANGE_DECISION_EVENT,
                required_rows = rows,
                indexed_count = progress.indexed_count,
                is_complete = progress.is_complete,
                elapsed_ms = waiting.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
            );
            return Ok(progress);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::GraphCursorRejected {
                snapshot_id: snapshot.to_owned(),
                detail: INDEX_NOT_SETTLED.to_owned(),
            });
        }
        index_moved(&mut changes).await;
    }
}

async fn settled_position<R, F>(
    read: &R,
    changes: &IndexChanges,
    snapshot: &str,
    sha: &str,
) -> Result<Option<u64>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let mut index_settled = false;
    let mut changes = changes.clone();
    let deadline = tokio::time::Instant::now() + INDEX_SETTLE_DEADLINE;
    loop {
        let position = read(ReadOperation::CommitPosition {
            snapshot: snapshot.to_owned(),
            sha: sha.to_owned(),
        })
        .await?
        .into_commit_position()?;
        if position.is_some() || index_settled {
            return Ok(position);
        }
        let progress = read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await?
            .into_commit_index_progress()?;
        if progress.is_complete {
            index_settled = true;
        } else if tokio::time::Instant::now() >= deadline {
            return Err(Error::GraphCursorRejected {
                snapshot_id: snapshot.to_owned(),
                detail: INDEX_NOT_SETTLED.to_owned(),
            });
        } else {
            index_moved(&mut changes).await;
        }
    }
}

pub async fn reveal_window<R, F>(
    read: &R,
    changes: &IndexChanges,
    known: Option<&str>,
    revision: &str,
    pinned_sha: Option<&str>,
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<(String, RevealOutcome)>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    at_snapshot(read, known, seed_filter, |snapshot| async move {
        let revealed = read(ReadOperation::RevealCommit {
            snapshot: snapshot.clone(),
            revision: revision.to_owned(),
        })
        .await?
        .into_reveal_commit()?;
        let sha = revealed.sha;
        let unpinned = revealed.range.filter(|_| pinned_sha.is_none());
        let range = match unpinned {
            Some(range) => range,
            None => {
                let Some(position) = settled_position(read, changes, &snapshot, &sha).await? else {
                    return Ok((sha, RevealOutcome::Unreachable));
                };
                read(ReadOperation::CommitRange {
                    snapshot,
                    start: window_start(position),
                    count: REVEAL_WINDOW_ROWS,
                    pinned_sha: pinned_sha.map(str::to_owned),
                })
                .await?
                .into_commit_range()?
            }
        };
        if !range.nodes.iter().any(|node| node.sha == sha) {
            return Err(Error::GraphCursorRejected {
                snapshot_id: range.snapshot,
                detail: WINDOW_MISSES_COMMIT.to_owned(),
            });
        }
        Ok((sha, RevealOutcome::Window(range)))
    })
    .await
}

pub async fn unreachable_commits<R, F>(
    read: &R,
    changes: &IndexChanges,
    shas: &[String],
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<Vec<String>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    at_snapshot(read, None, seed_filter, |snapshot| async move {
        let mut unreachable = Vec::new();
        for sha in shas {
            if settled_position(read, changes, &snapshot, sha).await?.is_none() {
                unreachable.push(sha.clone());
            }
        }
        Ok(unreachable)
    })
    .await
}

pub async fn index_page<R, F>(
    read: &R,
    changes: &IndexChanges,
    cursor: Option<&GraphCursor>,
    limit: u32,
    pinned_sha: Option<&str>,
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<GraphPage>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let fetch = |snapshot: String, start: u64| async move {
        let window_end = start.saturating_add(u64::from(limit));
        wait_indexed(read, changes, &snapshot, window_end.saturating_add(1)).await?;
        let pinned_sha = pinned_sha.map(str::to_owned);
        read(ReadOperation::CommitRange { snapshot, start, count: limit, pinned_sha })
            .await?
            .into_commit_range()
            .and_then(page_from_range)
    };
    match cursor {
        None => at_snapshot(read, None, seed_filter, |snapshot| fetch(snapshot, 0)).await,
        Some(cursor) => {
            let start = cursor.position.parse::<u64>().map_err(|_| Error::GraphCursorRejected {
                snapshot_id: cursor.snapshot_id.clone(),
                detail: CURSOR_POSITION_INVALID.to_owned(),
            })?;
            fetch(cursor.snapshot_id.clone(), start).await.map_err(|error| match error {
                Error::Validation { .. } | Error::HistorySnapshotExpired => {
                    Error::GraphCursorExpired { snapshot_id: cursor.snapshot_id.clone() }
                }
                other => other,
            })
        }
    }
}

pub fn first_window_preview(
    path: &str,
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<GraphPage> {
    let unnamed_heads = crate::jujutsu::unnamed_heads(Path::new(path))?;
    let (nodes, refs) =
        engine_git::capture_first_window_preview(path, seed_filter, &unnamed_heads)?;
    let mut layout = engine_shared::IncrementalGraphLayout::default();
    let (mut rows, resolved) = layout.push_batch(0, &nodes, &|_| Ok(true))?;
    crate::history_index::attach_resolved_edges(&nodes, &mut rows, resolved)?;
    let open_lanes = layout.open_lanes(&rows)?;
    Ok(GraphPage {
        snapshot_id: String::new(),
        refs,
        nodes,
        layout: rows,
        opening_rails: Vec::new(),
        open_lanes,
        marks: Default::default(),
        next_cursor: None,
        has_more: false,
        truncation: None,
    })
}

pub fn page_from_range(range: CommitRange) -> Result<GraphPage> {
    if range.layout.len() != range.nodes.len() {
        return Err(Error::Validation { reason: WINDOW_LAYOUT_MISMATCH.to_owned() });
    }
    let end = range.start.saturating_add(range.nodes.len() as u64);
    let has_more = end < range.indexed_count || !range.is_complete;
    let next_cursor = has_more
        .then(|| GraphCursor { snapshot_id: range.snapshot.clone(), position: end.to_string() });
    Ok(GraphPage {
        snapshot_id: range.snapshot,
        refs: Vec::new(),
        nodes: range.nodes,
        layout: range.layout,
        opening_rails: Vec::new(),
        open_lanes: Default::default(),
        marks: range.marks,
        next_cursor,
        has_more,
        truncation: None,
    })
}
