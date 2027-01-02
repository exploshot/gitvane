use gitvane_core::code_meaning::ChosenCodeMeaning;
use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::dashboard_source::RemoteSessionsProvider;
use workspace_runtime::explain_answers::ExplainAnswers;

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
    let answers = match &engine {
        Some(engine) => ExplainAnswers::Open(Arc::clone(engine)),
        None => ExplainAnswers::File(data_dir.to_path_buf()),
    };
    let meaning = Arc::new(ChosenCodeMeaning::new(Arc::clone(&store)));
    let code_index = CodeIndexService::new(data_dir.to_path_buf()).with_meaning(meaning);
    let servers = gitvane_core::lore_server::servers(Arc::clone(&store));
    let session =
        DashboardSession::open_with_cache(store, profile, reopener, sessions, cache, engine)?
            .with_explain_answers(answers)
            .with_preview_values(gitvane_core::preview_values::preview_values())
            .with_code_index(Arc::new(code_index))
            .with_lore_servers(servers);
    Ok((session, failure))
}
