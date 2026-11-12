use std::future::Future;
use std::time::Duration;

use shared_errors::{Error, Result};
use shared_types::{CommitRange, GraphLayoutEdge, GraphLayoutRow, GraphPage};

use crate::reads::{ReadOperation, ReadResult};

pub const REVEAL_WINDOW_ROWS: u32 = 1000;
pub const REVEAL_LEAD_ROWS: u64 = 200;
pub const INDEX_POLL_INTERVAL: Duration = Duration::from_millis(100);

const WINDOW_MISSES_COMMIT: &str = "history window does not contain the revealed commit";
const WINDOW_LAYOUT_MISMATCH: &str = "history window layout does not match its commits";
const WINDOW_ROW_BELOW_START: &str = "history window layout row precedes the window";

#[derive(Debug)]
pub enum RevealOutcome {
    Window(CommitRange),
    Unreachable,
}

pub fn window_start(position: u64) -> u64 {
    position.saturating_sub(REVEAL_LEAD_ROWS)
}

pub async fn open_index<R, F>(read: &R) -> Result<String>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    let status = read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await?
        .into_commit_index_status()?;
    Ok(status.snapshot)
}

pub async fn locate_window<R, F>(read: &R, snapshot: &str, sha: &str) -> Result<RevealOutcome>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    loop {
        let progress = read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await?
            .into_commit_index_progress()?;
        let position = read(ReadOperation::CommitPosition {
            snapshot: snapshot.to_owned(),
            sha: sha.to_owned(),
        })
        .await?
        .into_commit_position()?;
        match position {
            Some(position) => {
                let range = read(ReadOperation::CommitRange {
                    snapshot: snapshot.to_owned(),
                    start: window_start(position),
                    count: REVEAL_WINDOW_ROWS,
                    pinned_sha: None,
                })
                .await?
                .into_commit_range()?;
                if !range.nodes.iter().any(|node| node.sha == sha) {
                    return Err(Error::Validation { reason: WINDOW_MISSES_COMMIT.to_owned() });
                }
                return Ok(RevealOutcome::Window(range));
            }
            None if progress.is_complete => return Ok(RevealOutcome::Unreachable),
            None => tokio::time::sleep(INDEX_POLL_INTERVAL).await,
        }
    }
}

pub fn window_page(range: CommitRange) -> Result<GraphPage> {
    if range.layout.len() != range.nodes.len() {
        return Err(Error::Validation { reason: WINDOW_LAYOUT_MISMATCH.to_owned() });
    }
    let start = usize::try_from(range.start)
        .map_err(|_| Error::Validation { reason: WINDOW_ROW_BELOW_START.to_owned() })?;
    let layout =
        range.layout.into_iter().map(|row| rebase_row(row, start)).collect::<Result<Vec<_>>>()?;
    Ok(GraphPage {
        snapshot_id: range.snapshot,
        refs: Vec::new(),
        nodes: range.nodes,
        layout,
        opening_rails: Vec::new(),
        next_cursor: None,
        has_more: false,
        truncation: None,
    })
}

fn rebase_row(row: GraphLayoutRow, start: usize) -> Result<GraphLayoutRow> {
    let local = |value: usize| {
        value
            .checked_sub(start)
            .ok_or_else(|| Error::Validation { reason: WINDOW_ROW_BELOW_START.to_owned() })
    };
    let edges = row
        .edges
        .into_iter()
        .map(|edge| Ok(GraphLayoutEdge { parent_row: local(edge.parent_row)?, ..edge }))
        .collect::<Result<Vec<_>>>()?;
    Ok(GraphLayoutRow { row: local(row.row)?, edges, ..row })
}
