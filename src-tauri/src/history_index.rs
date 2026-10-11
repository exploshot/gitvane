use crate::ipc::dispatch::HistoryAdmission;
use shared_errors::{Error, Result};
use shared_types::repository_insights::{ActivityQuery, RepositoryActivity};
use shared_types::{CommitRange, GraphSeedFilter, HistoryIndexStatus};
use std::sync::Arc;
use tauri::Emitter;
const PROGRESS_EVENT: &str = "history-index-progress";

pub struct HistoryIndexService(Arc<workspace_runtime::history_index::HistoryIndexService>);
impl HistoryIndexService {
    pub fn new(db: Arc<store::StoreHandle>, app: tauri::AppHandle) -> Result<Self> {
        Ok(Self(Arc::new(workspace_runtime::history_index::HistoryIndexService::new(
            db,
            crate::ipc::dispatch::repository_scope_handle(),
            crate::ipc::dispatch::history_scheduler()?,
            tauri::async_runtime::handle().inner().clone(),
            Arc::new(move |progress| {
                app.emit(PROGRESS_EVENT, progress)
                    .map_err(|error| Error::Validation { reason: error.to_string() })
            }),
        ))))
    }
    pub fn runtime_service(&self) -> Arc<workspace_runtime::history_index::HistoryIndexService> {
        Arc::clone(&self.0)
    }
    pub(crate) fn start(
        &self,
        repo: String,
        filter: Option<GraphSeedFilter>,
        admission: HistoryAdmission,
        retry_failed: bool,
    ) -> Result<HistoryIndexStatus> {
        self.0.start_admitted_history(repo, filter, admission.runtime_admission()?, retry_failed)
    }
    pub(crate) fn progress(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
    ) -> Result<HistoryIndexStatus> {
        self.0.progress(&admission.runtime_admission()?, snapshot)
    }
    pub(crate) fn activity(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        query: &ActivityQuery,
    ) -> Result<RepositoryActivity> {
        self.0.activity(&admission.runtime_admission()?, snapshot, query)
    }
    pub(crate) fn range(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        start: u64,
        count: u32,
        pinned_sha: Option<&str>,
    ) -> Result<CommitRange> {
        self.0.range(&admission.runtime_admission()?, snapshot, start, count, pinned_sha)
    }
    pub(crate) fn position<C>(
        &self,
        admission: &HistoryAdmission,
        snapshot: &str,
        sha: &str,
        checkpoint: C,
    ) -> Result<Option<u64>>
    where
        C: FnMut() -> Result<()>,
    {
        self.0.position(&admission.runtime_admission()?, snapshot, sha, checkpoint)
    }
    pub fn shutdown(&self) -> Result<()> {
        self.0.shutdown()
    }
}
