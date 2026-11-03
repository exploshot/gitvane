use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, ProgrammeRejection};
use shared_types::programme::{
    ProgrammeAgentQuestionsRequest, ProgrammeAnalysis, ProgrammeAnswerRequest, ProgrammeAskRequest,
    ProgrammeQuestionList, ProgrammeQuestionMutation, ProgrammeQuestionTransitionRequest,
    ProgrammeSuggestionResolutionRequest,
};
use tauri::State;
use workspace_runtime::programme_questions;

use crate::error::IpcError;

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
pub fn programme_show(
    store: State<'_, Arc<store::SqlStore>>,
    programme_id: String,
    current_pr_id: Option<String>,
) -> Result<ProgrammeAnalysis, IpcError> {
    workspace_runtime::programme::load_and_analyse_programme(
        &store,
        &programme_id,
        current_pr_id.as_deref(),
    )
    .map_err(IpcError::from)
}
