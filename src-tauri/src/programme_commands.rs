use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, ProgrammeRejection};
use shared_types::flow::FlowExecution;
use shared_types::programme::{
    Programme, ProgrammeAgentQuestionsRequest, ProgrammeAnalysis, ProgrammeAnswerRequest,
    ProgrammeApprovalReceipt, ProgrammeAskRequest, ProgrammeBuildWindow, ProgrammePr,
    ProgrammePrApprovalState, ProgrammeQuestionList, ProgrammeQuestionMutation,
    ProgrammeQuestionTransitionRequest, ProgrammeQueuedBuild, ProgrammeRankedPr,
    ProgrammeSuggestionResolutionRequest, ProviderPrIdentity,
};
use tauri::{AppHandle, Manager, State};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::programme_actions;
use workspace_runtime::programme_questions;

use crate::error::IpcError;
use crate::ipc::dispatch::repository_scope;

const RUN_SERVICES_UNAVAILABLE: &str = "run services unavailable";

#[tauri::command]
#[specta::specta]
pub async fn programme_list(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<Programme>, IpcError> {
    workspace_runtime::programme::list(&store).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_show(
    store: State<'_, Arc<store::SqlStore>>,
    programme_id: String,
    current_pr_id: Option<String>,
) -> Result<ProgrammeAnalysis, IpcError> {
    workspace_runtime::programme_imports::current_analysis(
        &store,
        &programme_id,
        current_pr_id.as_deref(),
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_approve(
    programme_id: String,
    pr_key: String,
    expected_revision: i64,
    approved_content_hash: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeApprovalReceipt, IpcError> {
    workspace_runtime::programme::approve(
        &store,
        &programme_id,
        &pr_key,
        expected_revision,
        &approved_content_hash,
    )
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_queued_builds(
    programme_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<ProgrammeQueuedBuild>, IpcError> {
    workspace_runtime::programme::load_queued_builds(&store, &programme_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_approval_states(
    programme_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<ProgrammePrApprovalState>, IpcError> {
    workspace_runtime::programme::load_approval_states(&store, &programme_id)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_start_ready_build(
    programme_id: String,
    pr_key: String,
    repository_path: String,
    target_branch: String,
    configured_flow_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let gate = workspace_runtime::programme::ready_build_gate(&store, &programme_id, &pr_key)?;
    let services = app
        .try_state::<Arc<RunServices>>()
        .ok_or(Error::Ipc { detail: RUN_SERVICES_UNAVAILABLE.to_owned() })?;
    workspace_runtime::programme::start_ready_build(
        Arc::clone(store.inner()),
        crate::flow_commands::live_flow_runner(&store, &services, &app),
        gate,
        repository_path,
        target_branch,
        configured_flow_id,
    )
    .await
    .map_err(IpcError::from)
}

fn now_ms() -> Result<i64, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Programme { reason: ProgrammeRejection::InvalidClock })?;
    i64::try_from(elapsed.as_millis())
        .map_err(|_| Error::Programme { reason: ProgrammeRejection::InvalidClock })
}

#[tauri::command]
#[specta::specta]
pub async fn programme_list_questions(
    programme_id: String,
    pr_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeQuestionList, IpcError> {
    programme_questions::list_questions(store.as_ref(), &programme_id, pr_id.as_deref())
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_ask(
    request: ProgrammeAskRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeQuestionMutation, IpcError> {
    programme_questions::ask_question(store.as_ref(), request, now_ms()?).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_answer(
    request: ProgrammeAnswerRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeQuestionMutation, IpcError> {
    programme_questions::answer_question(
        store.as_ref(),
        request,
        programme_questions::LOCAL_DECISION_ACTOR,
        now_ms()?,
    )
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_reopen(
    request: ProgrammeQuestionTransitionRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeQuestionMutation, IpcError> {
    programme_questions::reopen_question(store.as_ref(), request, now_ms()?).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_resolve_suggestion(
    request: ProgrammeSuggestionResolutionRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeQuestionMutation, IpcError> {
    programme_questions::resolve_suggestion(store.as_ref(), request, now_ms()?)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_set_agent_questions_enabled(
    request: ProgrammeAgentQuestionsRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeQuestionList, IpcError> {
    programme_questions::set_agent_questions_enabled(store.as_ref(), request, now_ms()?)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_list_for_repository(
    repository_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<Programme>, IpcError> {
    programme_actions::list(&store, repository_id.as_deref()).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn programme_create(
    title: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeAnalysis, IpcError> {
    programme_actions::create(&store, title, now_ms()?).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_next(
    programme_id: String,
    limit: usize,
    current_pr_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<ProgrammeRankedPr>, IpcError> {
    programme_actions::next(&store, &programme_id, current_pr_id.as_deref(), limit)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_mark_read(
    programme_id: String,
    pr_id: String,
    expected_revision: i64,
    expected_content_hash: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeAnalysis, IpcError> {
    programme_actions::mark_read(
        &store,
        &programme_id,
        &pr_id,
        expected_revision,
        &expected_content_hash,
        now_ms()?,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn programme_window_get(
    programme_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<ProgrammeBuildWindow>, IpcError> {
    programme_actions::window_get(&store, &programme_id).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_window_set(
    programme_id: String,
    window: ProgrammeBuildWindow,
    expected_revision: i64,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeAnalysis, IpcError> {
    programme_actions::window_set(&store, &programme_id, window, expected_revision, now_ms()?)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_nearby(
    programme_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<ProgrammePr>, IpcError> {
    workspace_runtime::programme_imports::nearby(&store, &programme_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_add_provider(
    programme_id: String,
    identity: ProviderPrIdentity,
    expected_revision: i64,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeAnalysis, IpcError> {
    workspace_runtime::programme_imports::add_provider(
        &store,
        &programme_id,
        identity,
        expected_revision,
        now_ms()?,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn programme_create_from_stack(
    title: String,
    repository_path: String,
    stack_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ProgrammeAnalysis, IpcError> {
    workspace_runtime::programme_imports::create_from_stack(
        &store,
        title,
        &repository_path,
        &stack_id,
        now_ms()?,
    )
    .await
    .map_err(IpcError::from)
}
