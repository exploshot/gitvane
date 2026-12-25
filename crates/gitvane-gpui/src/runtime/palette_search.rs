use tokio::sync::mpsc::UnboundedSender;

use super::*;
use crate::model::{CommitRanking, PaletteCommit};

impl RepositoryRuntime {
    pub fn palette_commits(
        &self,
        path: PathBuf,
        term: String,
        seed_filter: Option<GraphSeedFilter>,
        updates: UnboundedSender<Vec<PaletteCommit>>,
    ) -> index_ready::IndexRead<Vec<PaletteCommit>> {
        let session = Arc::clone(&self.session);
        index_ready::subscribed(&self.handle, async move {
            let operation = ReadOperation::CommitIndexStatus { seed_filter, retry_failed: false };
            let status = session.load(path.clone(), operation).await?.into_commit_index_status()?;
            let signal = index_ready::IndexSignal::of(&session, &path);
            let mut wake = index_ready::IndexWake::new(signal);
            let mut ranking = CommitRanking::new(&term);
            let mut start = 0;
            let mut sent = Vec::new();
            loop {
                wake.mark();
                let operation = ReadOperation::CommitRange {
                    snapshot: status.snapshot.clone(),
                    start,
                    count: crate::theme::PALETTE_COMMIT_PAGE,
                    pinned_sha: None,
                };
                let range = session.load(path.clone(), operation).await?.into_commit_range()?;
                start += range.nodes.len() as u64;
                ranking.take(&range.nodes);
                if ranking.is_full() || range.is_complete && start >= range.indexed_count {
                    return Ok(ranking.hits());
                }
                let hits = ranking.hits();
                if hits != sent {
                    updates.send(hits.clone()).map_err(|_| Error::HistoryIndexCancelled)?;
                    sent = hits;
                }
                if range.nodes.is_empty() && !wake.wait(index_ready::INDEX_WAIT_LIMIT).await? {
                    return Err(Error::HistoryIndexTimeout);
                }
            }
        })
    }

    pub fn palette_files(&self, path: PathBuf, revision: String) -> RuntimeFuture<Vec<String>> {
        let operation =
            ReadOperation::ListFiles { revision: Some(revision), pathspecs: Vec::new() };
        self.read_operation(path, operation, ReadResult::into_list_files)
    }
}
