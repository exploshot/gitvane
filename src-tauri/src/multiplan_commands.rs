use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, MultiplanRejection};
use shared_types::flow::FlowExecution;
use shared_types::multiplan::{
    Multiplan, MultiplanAgentQuestionsRequest, MultiplanAnalysis, MultiplanAnswerRequest,
    MultiplanApprovalReceipt, MultiplanAskRequest, MultiplanBuildWindow, MultiplanPr,
    MultiplanPrApprovalState, MultiplanQuestionList, MultiplanQuestionMutation,
    MultiplanQuestionTransitionRequest, MultiplanQueuedBuild, MultiplanRankedPr,
    MultiplanSuggestionResolutionRequest, ProviderPrIdentity,
};
use tauri::{AppHandle, Manager, State};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::multiplan_actions;
use workspace_runtime::multiplan_questions;

use crate::error::IpcError;
use crate::ipc::dispatch::{GitOperationKind, repository_scope, run_repository_identity_operation};

const RUN_SERVICES_UNAVAILABLE: &str = "run services unavailable";

#[tauri::command]
#[specta::specta]
pub async fn multiplan_list(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<Multiplan>, IpcError> {
    workspace_runtime::multiplan::list(&store).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_show(
    store: State<'_, Arc<store::SqlStore>>,
    multiplan_id: String,
    current_pr_id: Option<String>,
) -> Result<MultiplanAnalysis, IpcError> {
    workspace_runtime::multiplan_imports::current_analysis(
        &store,
        &multiplan_id,
        current_pr_id.as_deref(),
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_approve(
    multiplan_id: String,
    pr_key: String,
    expected_revision: i64,
    approved_content_hash: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanApprovalReceipt, IpcError> {
    workspace_runtime::multiplan::approve(
        &store,
        &multiplan_id,
        &pr_key,
        expected_revision,
        &approved_content_hash,
    )
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_queued_builds(
    multiplan_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<MultiplanQueuedBuild>, IpcError> {
    workspace_runtime::multiplan::load_queued_builds(&store, &multiplan_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_approval_states(
    multiplan_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<MultiplanPrApprovalState>, IpcError> {
    workspace_runtime::multiplan::load_approval_states(&store, &multiplan_id)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_start_ready_build(
    multiplan_id: String,
    pr_key: String,
    repository_path: String,
    target_branch: String,
    configured_flow_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let gate = workspace_runtime::multiplan::ready_build_gate(&store, &multiplan_id, &pr_key)?;
    let services = app
        .try_state::<Arc<RunServices>>()
        .ok_or(Error::Ipc { detail: RUN_SERVICES_UNAVAILABLE.to_owned() })?;
    workspace_runtime::multiplan::start_ready_build(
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
        .map_err(|_| Error::Multiplan { reason: MultiplanRejection::InvalidClock })?;
    i64::try_from(elapsed.as_millis())
        .map_err(|_| Error::Multiplan { reason: MultiplanRejection::InvalidClock })
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_list_questions(
    multiplan_id: String,
    pr_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanQuestionList, IpcError> {
    multiplan_questions::list_questions(store.as_ref(), &multiplan_id, pr_id.as_deref())
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_ask(
    request: MultiplanAskRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanQuestionMutation, IpcError> {
    multiplan_questions::ask_question(store.as_ref(), request, now_ms()?).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_answer(
    request: MultiplanAnswerRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanQuestionMutation, IpcError> {
    multiplan_questions::answer_question(
        store.as_ref(),
        request,
        multiplan_questions::LOCAL_DECISION_ACTOR,
        now_ms()?,
    )
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_reopen(
    request: MultiplanQuestionTransitionRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanQuestionMutation, IpcError> {
    multiplan_questions::reopen_question(store.as_ref(), request, now_ms()?).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_resolve_suggestion(
    request: MultiplanSuggestionResolutionRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanQuestionMutation, IpcError> {
    multiplan_questions::resolve_suggestion(store.as_ref(), request, now_ms()?)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_set_agent_questions_enabled(
    request: MultiplanAgentQuestionsRequest,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanQuestionList, IpcError> {
    multiplan_questions::set_agent_questions_enabled(store.as_ref(), request, now_ms()?)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_list_for_repository(
    repository_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<Multiplan>, IpcError> {
    multiplan_actions::list(&store, repository_id.as_deref()).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn multiplan_create(
    title: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanAnalysis, IpcError> {
    multiplan_actions::create(&store, title, now_ms()?).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_next(
    multiplan_id: String,
    limit: usize,
    current_pr_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<MultiplanRankedPr>, IpcError> {
    multiplan_actions::next(&store, &multiplan_id, current_pr_id.as_deref(), limit)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_mark_read(
    multiplan_id: String,
    pr_id: String,
    expected_revision: i64,
    expected_content_hash: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanAnalysis, IpcError> {
    multiplan_actions::mark_read(
        &store,
        &multiplan_id,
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
pub fn multiplan_window_get(
    multiplan_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<MultiplanBuildWindow>, IpcError> {
    multiplan_actions::window_get(&store, &multiplan_id).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_window_set(
    multiplan_id: String,
    window: MultiplanBuildWindow,
    expected_revision: i64,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanAnalysis, IpcError> {
    multiplan_actions::window_set(&store, &multiplan_id, window, expected_revision, now_ms()?)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_nearby(
    multiplan_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<MultiplanPr>, IpcError> {
    workspace_runtime::multiplan_imports::nearby(&store, &multiplan_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_add_provider(
    multiplan_id: String,
    identity: ProviderPrIdentity,
    expected_revision: i64,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanAnalysis, IpcError> {
    workspace_runtime::multiplan_imports::add_provider(
        &store,
        &multiplan_id,
        identity,
        expected_revision,
        now_ms()?,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn multiplan_create_from_stack(
    title: String,
    repository_path: String,
    stack_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<MultiplanAnalysis, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let repository_identity =
        run_repository_identity_operation(repository_path, GitOperationKind::Read, Ok).await?;
    workspace_runtime::multiplan_imports::create_from_stack_at_identity(
        &store,
        title,
        &repository_identity,
        &stack_id,
        now_ms()?,
    )
    .await
    .map_err(IpcError::from)
}
