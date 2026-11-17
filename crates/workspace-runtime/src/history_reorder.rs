use std::future::Future;

use shared_errors::Result;
use shared_types::history_reorder::HistoryReorderPreflight;

use crate::reads::{ReadOperation, ReadResult};

pub async fn history_reorder_preflight<R, F>(
    read: &R,
    branch_name: String,
) -> Result<HistoryReorderPreflight>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::HistoryReorderPreflight { branch_name })
        .await?
        .into_history_reorder_preflight()
}
