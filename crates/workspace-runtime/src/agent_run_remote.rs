use crate::agent_author::{AuthorArtifact, AuthorPublishOutcome, RunBrief, author_run_request};
use crate::agent_run_credential::InjectedCredential;
use crate::agent_run_ownership::{
    MAX_AGENT_RUN_RESULT_BYTES, OwnershipField, OwnershipFieldResult, OwnershipPage,
    ownership_field, ownership_page,
};
use crate::agent_runs::{RunOutputRead, RunServices};
use crate::repository_scope::RepositoryAdmission;
use serde::{Deserialize, Serialize};
use shared_errors::{
    AgentRunError, AgentToolingRejection, CompanionRejection, Error, InvalidRequestSite, Result,
    RunHostUnavailableReason,
};
use shared_types::account_registry::AccountId;
use shared_types::agent_history::{
    AgentArtifactChunk, AgentRunDetail, AgentRunLog, AgentRunLogCursor,
};
use shared_types::agent_run_changes::AgentRunChanges;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentRunReplay, AgentRunRequest, RunState,
};
use shared_types::agent_tooling::{ToolCallAnswer, WaitingToolCall};
use shared_types::microvm::SessionDescription;
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use std::path::Path;
use std::sync::Arc;

pub const PERSISTENT_AGENT_RUN_HOST: &str = "persistent agent run host";
const RESULT_TOO_LARGE: &str = "agent result exceeds the output limit";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunInstruction {
    pub run_id: AgentRunId,
    pub phone: String,
    pub body: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum AgentRunOperation {
    Start(Box<AgentRunRequest>),
    StartInjected {
        request: Box<AgentRunRequest>,
        credential: InjectedCredential,
    },
    StartAuthor {
        head: String,
        title: String,
        instructions: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<AccountId>,
    },
    Show {
        run_id: AgentRunId,
    },
    Detail {
        run_id: AgentRunId,
        after_step_sequence: Option<u64>,
        after_artifact_id: Option<String>,
        limit: u32,
    },
    ReadOutput {
        run_id: AgentRunId,
    },
    Changes {
        run_id: AgentRunId,
    },
    List {
        cursor: Option<String>,
        limit: u32,
    },
    Stats,
    Replay {
        since_sequence: u64,
    },
    Artifact {
        #[serde(rename = "runId")]
        run_id: AgentRunId,
        #[serde(rename = "artifactId")]
        artifact_id: String,
        offset: u64,
        #[serde(rename = "maxBytes")]
        max_bytes: u32,
    },
    Author {
        #[serde(rename = "runId")]
        run_id: AgentRunId,
    },
    Publish {
        #[serde(rename = "runId")]
        run_id: AgentRunId,
    },
    Session {
        #[serde(rename = "runId")]
        run_id: AgentRunId,
    },
    Log {
        #[serde(rename = "runId")]
        run_id: AgentRunId,
        after: Option<AgentRunLogCursor>,
    },
    Owners {
        cursor: Option<String>,
    },
    OwnerField {
        cursor: String,
        field: OwnershipField,
        offset: usize,
        revision: Option<String>,
    },
    Pause {
        run_id: AgentRunId,
        revision: u64,
        expected_fence: Option<u64>,
    },
    Resume {
        run_id: AgentRunId,
        revision: u64,
        expected_fence: Option<u64>,
    },
    Cancel {
        run_id: AgentRunId,
        revision: u64,
        expected_fence: Option<u64>,
    },
    Steer {
        revision: u64,
        instruction: RunInstruction,
    },
    WaitingToolCalls,
    CompanionWaitingToolCalls,
    AnswerToolCall(ToolCallAnswer),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum AgentRunResult {
    Run(AgentRun),
    Detail(Box<AgentRunDetail>),
    Output(AgentRunOutput),
    Changes(AgentRunChanges),
    List(AgentRunPage),
    Stats(RepositoryAgentRunStatsOutcome),
    Replay(AgentRunReplay),
    Artifact(AgentArtifactChunk),
    Author(AuthorArtifact),
    Publish(AuthorPublishOutcome),
    Session(SessionDescription),
    Log(Option<AgentRunLog>),
    Owners(OwnershipPage),
    OwnerField(OwnershipFieldResult),
    WaitingToolCalls(Vec<WaitingToolCall>),
    ToolCallAnswered,
}

impl AgentRunResult {
    pub fn matches(&self, operation: &AgentRunOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Run(_), AgentRunOperation::Start(_))
                | (Self::Run(_), AgentRunOperation::StartInjected { .. })
                | (Self::Run(_), AgentRunOperation::StartAuthor { .. })
                | (Self::Run(_), AgentRunOperation::Show { .. })
                | (Self::Run(_), AgentRunOperation::Pause { .. })
                | (Self::Run(_), AgentRunOperation::Resume { .. })
                | (Self::Run(_), AgentRunOperation::Cancel { .. })
                | (Self::Run(_), AgentRunOperation::Steer { .. })
                | (Self::Detail(_), AgentRunOperation::Detail { .. })
                | (Self::Output(_) | Self::Log(_), AgentRunOperation::ReadOutput { .. })
                | (Self::Changes(_), AgentRunOperation::Changes { .. })
                | (Self::List(_), AgentRunOperation::List { .. })
                | (Self::Stats(_), AgentRunOperation::Stats)
                | (Self::Replay(_), AgentRunOperation::Replay { .. })
                | (Self::Artifact(_), AgentRunOperation::Artifact { .. })
                | (Self::Author(_), AgentRunOperation::Author { .. })
                | (Self::Publish(_), AgentRunOperation::Publish { .. })
                | (Self::Session(_), AgentRunOperation::Session { .. })
                | (Self::Log(_), AgentRunOperation::Log { .. })
                | (Self::Owners(_), AgentRunOperation::Owners { .. })
                | (Self::OwnerField(_), AgentRunOperation::OwnerField { .. })
                | (
                    Self::WaitingToolCalls(_),
                    AgentRunOperation::WaitingToolCalls
                        | AgentRunOperation::CompanionWaitingToolCalls
                )
                | (Self::ToolCallAnswered, AgentRunOperation::AnswerToolCall(_))
        )
    }
}

fn refused() -> Error {
    Error::RepositoryNotInSession { path: None }
}

fn bounded_read(result: AgentRunResult) -> Result<AgentRunResult> {
    let bytes = serde_json::to_vec(&result)
        .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    if bytes.len() > MAX_AGENT_RUN_RESULT_BYTES {
        return Err(Error::Validation { reason: RESULT_TOO_LARGE.to_owned() });
    }
    Ok(result)
}

fn repository_path(admission: &RepositoryAdmission) -> Result<String> {
    admission
        .canonical()
        .to_str()
        .map(str::to_owned)
        .ok_or(Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))
}

fn admit_start(
    services: &RunServices,
    admission: &RepositoryAdmission,
    request: &AgentRunRequest,
) -> Result<()> {
    if Path::new(&request.repository_path) == admission.canonical()
        || Path::new(&services.admit_path(&request.repository_path)?) == admission.common()
    {
        return Ok(());
    }
    Err(refused())
}

async fn granted_run(
    services: &RunServices,
    admission: &RepositoryAdmission,
    run_id: AgentRunId,
) -> Result<AgentRun> {
    let run = services.get(run_id).await?;
    if Path::new(&run.repository_id) != admission.common() {
        return Err(refused());
    }
    Ok(run)
}

async fn granted_waiting_calls(
    services: &RunServices,
    admission: &RepositoryAdmission,
    desktop: bool,
) -> Result<Vec<WaitingToolCall>> {
    let mut granted = Vec::new();
    let calls = services.waiting_tool_calls().list_for_companion()?;
    for call in calls {
        match services.get(call.run_id).await {
            Ok(run) if Path::new(&run.repository_id) == admission.common() => granted.push(call),
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(code = error.code(), "a waiting tool call is not listed");
            }
        }
    }
    if desktop {
        services.waiting_tool_calls().shown_on_desktop(&granted);
    }
    Ok(granted)
}

async fn admitted_run(
    services: &RunServices,
    admission: &RepositoryAdmission,
    run_id: AgentRunId,
) -> Result<AgentRun> {
    let run = granted_run(services, admission, run_id).await?;
    match services.settle_lost(run_id).await? {
        Some(settled) => Ok(settled),
        None => Ok(run),
    }
}

async fn controlled_revision(
    services: &RunServices,
    admission: &RepositoryAdmission,
    run_id: AgentRunId,
    revision: u64,
    expected_fence: Option<u64>,
) -> Result<u64> {
    let run = granted_run(services, admission, run_id).await?;
    if let Some(fence) = expected_fence {
        services.verify_fence(run_id, fence).await?;
    }
    match services.settle_lost(run_id).await? {
        Some(settled) if run.revision == revision && settled.state == RunState::RecoveryBlocked => {
            Ok(settled.revision)
        }
        _ => Ok(revision),
    }
}

async fn settled_page(
    services: &RunServices,
    repository_path: String,
    cursor: Option<String>,
    limit: u32,
) -> Result<AgentRunPage> {
    let page = services.list(repository_path.clone(), cursor.clone(), limit).await?;
    let mut settled = false;
    for run in page.rows() {
        settled |= services.settle_lost(run.run_id).await?.is_some();
    }
    if settled { services.list(repository_path, cursor, limit).await } else { Ok(page) }
}

pub async fn execute(
    services: &RunServices,
    admission: &Arc<RepositoryAdmission>,
    operation: AgentRunOperation,
) -> Result<AgentRunResult> {
    match operation {
        AgentRunOperation::Start(request) => {
            admit_start(services, admission, &request)?;
            services.submit_external_admitted(*request).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::StartInjected { request, credential } => {
            admit_start(services, admission, &request)?;
            services
                .submit_external_admitted_with_credential(
                    *request,
                    Some(credential.into_profile()?),
                )
                .await
                .map(AgentRunResult::Run)
        }
        AgentRunOperation::StartAuthor { head, title, instructions, account } => {
            let request = author_run_request(
                services,
                &repository_path(admission)?,
                &head,
                RunBrief { title: &title, instructions: &instructions, account: account.as_ref() },
            )?;
            services.submit_external_admitted(request).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Show { run_id } => {
            admitted_run(services, admission, run_id).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Detail { run_id, after_step_sequence, after_artifact_id, limit } => {
            admitted_run(services, admission, run_id).await?;
            let detail =
                services.detail(run_id, after_step_sequence, after_artifact_id, limit).await?;
            Ok(AgentRunResult::Detail(Box::new(detail)))
        }
        AgentRunOperation::ReadOutput { run_id } => {
            admitted_run(services, admission, run_id).await?;
            match services.current_output(run_id).await? {
                RunOutputRead::Finished(output) => Ok(AgentRunResult::Output(output)),
                RunOutputRead::Working(log) => bounded_read(AgentRunResult::Log(log)),
            }
        }
        AgentRunOperation::Changes { run_id } => {
            admitted_run(services, admission, run_id).await?;
            bounded_read(AgentRunResult::Changes(services.run_changes(run_id).await?))
        }
        AgentRunOperation::List { cursor, limit } => {
            settled_page(services, repository_path(admission)?, cursor, limit)
                .await
                .map(AgentRunResult::List)
        }
        AgentRunOperation::Stats => crate::agent_stats::repository_agent_run_stats(
            services,
            repository_path(admission)?,
            None,
        )
        .await
        .map(AgentRunResult::Stats),
        AgentRunOperation::Replay { since_sequence } => services
            .replay_events_since(repository_path(admission)?, since_sequence)
            .await
            .map(AgentRunResult::Replay),
        AgentRunOperation::Artifact { run_id, artifact_id, offset, max_bytes } => {
            admitted_run(services, admission, run_id).await?;
            let chunk =
                services.read_artifact_chunk(run_id, artifact_id, offset, max_bytes).await?;
            bounded_read(AgentRunResult::Artifact(chunk))
        }
        AgentRunOperation::Author { run_id } => {
            admitted_run(services, admission, run_id).await?;
            let artifact = services.get_author_artifact(run_id).await?;
            bounded_read(AgentRunResult::Author(artifact))
        }
        AgentRunOperation::Publish { run_id } => {
            admitted_run(services, admission, run_id).await?;
            let outcome = services.publish_author(Arc::clone(admission), run_id).await?;
            bounded_read(AgentRunResult::Publish(outcome))
        }
        AgentRunOperation::Session { run_id } => {
            admitted_run(services, admission, run_id).await?;
            let session = services.get_session_description(run_id).await?;
            bounded_read(AgentRunResult::Session(session))
        }
        AgentRunOperation::Log { run_id, after } => {
            admitted_run(services, admission, run_id).await?;
            bounded_read(AgentRunResult::Log(services.live_log(run_id, after)?))
        }
        AgentRunOperation::Owners { cursor } => {
            let snapshot = services.list_worktree_ownership(repository_path(admission)?).await?;
            Ok(AgentRunResult::Owners(ownership_page(snapshot, cursor)?))
        }
        AgentRunOperation::OwnerField { cursor, field, offset, revision } => {
            let snapshot = services.list_worktree_ownership(repository_path(admission)?).await?;
            bounded_read(AgentRunResult::OwnerField(ownership_field(
                snapshot, cursor, field, offset, revision,
            )?))
        }
        AgentRunOperation::Pause { run_id, revision, expected_fence } => {
            let revision =
                controlled_revision(services, admission, run_id, revision, expected_fence).await?;
            services.pause(run_id, revision).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Resume { run_id, revision, expected_fence } => {
            let revision =
                controlled_revision(services, admission, run_id, revision, expected_fence).await?;
            services.resume(run_id, revision).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Cancel { run_id, revision, expected_fence } => {
            let revision =
                controlled_revision(services, admission, run_id, revision, expected_fence).await?;
            services.cancel(run_id, revision).await.map(AgentRunResult::Run)
        }
        AgentRunOperation::Steer { revision, instruction } => {
            let run = granted_run(services, admission, instruction.run_id).await?;
            if run.revision != revision {
                return Err(Error::Companion { reason: CompanionRejection::StateChanged });
            }
            let bus = services.bus().cloned().ok_or(Error::AgentRunHostUnavailable {
                reason: RunHostUnavailableReason::InitializationFailed,
            })?;
            services.instruct(bus, instruction, || Ok(())).await?;
            Ok(AgentRunResult::Run(run))
        }
        AgentRunOperation::WaitingToolCalls => {
            let calls = granted_waiting_calls(services, admission, true).await?;
            bounded_read(AgentRunResult::WaitingToolCalls(calls))
        }
        AgentRunOperation::CompanionWaitingToolCalls => {
            let calls = granted_waiting_calls(services, admission, false).await?;
            bounded_read(AgentRunResult::WaitingToolCalls(calls))
        }
        AgentRunOperation::AnswerToolCall(answer) => {
            let calls = granted_waiting_calls(services, admission, false).await?;
            if !calls.iter().any(|call| call.call_id == answer.call_id) {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::CallNotWaiting });
            }
            services.waiting_tool_calls().answer(answer).await?;
            Ok(AgentRunResult::ToolCallAnswered)
        }
    }
}
