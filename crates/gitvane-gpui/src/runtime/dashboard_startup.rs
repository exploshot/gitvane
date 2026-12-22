use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::dashboard_source::RemoteSessionsProvider;

pub fn open_dashboard_session(
    store: Arc<store::SqlStore>,
    profile: RecentRepositoryProfile,
    reopener: Arc<dyn RemoteReopener>,
    sessions: RemoteSessionsProvider,
    cache: Arc<store::StoreHandle>,
    data_dir: &Path,
) -> Result<(DashboardSession, Option<Error>)> {
    let (engine, failure) = match store::open_cache_engine(data_dir) {
        Ok(engine) => (Some(Arc::new(engine)), None),
        Err(error) => (None, Some(error)),
    };
    let session =
        DashboardSession::open_with_cache(store, profile, reopener, sessions, cache, engine)?
            .with_code_index(Arc::new(CodeIndexService::new(data_dir.to_path_buf())));
    Ok((session, failure))
}
