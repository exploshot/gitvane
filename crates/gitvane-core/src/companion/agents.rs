use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::{
    AgentRunError, CompanionRejection, Error, FlowRejection, Result, RunHostUnavailableReason,
};
use shared_types::account_registry::{AccountId, AccountRegistry, AccountToolKind};
use shared_types::agent_runtime::{AgentRun, AgentRunId};
use shared_types::companion::{
    COMPANION_AGENT_START_TARGET, COMPANION_RUN_ORIGIN, CompanionAgentAccount,
    CompanionAgentBranch, CompanionAgentFlow, CompanionAgentOptions, CompanionAgentPlace,
    CompanionAgentTask, CompanionAgentWork, CompanionAgentWrite, CompanionDevice,
    CompanionFlowExecution, CompanionOutcome, CompanionReply,
};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowPackage};
use shared_types::text_safety::{bounded_line, is_bidi_control, is_invisible_format};
use shared_types::{RefKind, RepositoryAgentChoice};
use store::SqlStore;
use team_docs::encode_hex;
use workspace_runtime::agent_author::{MAX_AUTHOR_TITLE_BYTES, RunBrief};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::flow_library;
use workspace_runtime::flow_service::{self, FlowService};
use workspace_runtime::flow_spending::automatic_may_pay_by_key;
use workspace_runtime::reads::ReadOperation;

use super::repository::RepositoryReader;
use super::work::Noted;
use super::{COMPANION_OPERATION, CompanionHost, FlowStep, Right, Work, digest, rejected, text};
use crate::agent_run_setup::{
    AgentTaskStart, agent_task_request, run_account_profiles, submit_agent_run,
};
use crate::antigravity::{self, AntigravityAvailability};
use crate::flow_start::{installed_check_guest, live_flow_runner};
use crate::model_providers::{agent_settings_status, agent_setup_gaps};
use crate::run_host;

const MAX_AGENT_BRANCHES: usize = 200;
const MAX_AGENT_ACCOUNTS: usize = 50;
const MAX_AGENT_FLOWS: usize = 50;
const MAX_FLOW_EXECUTIONS: usize = 20;
const MAX_ORIGIN_NAME_CHARACTERS: usize = 30;

struct AgentJob {
    session: Arc<DashboardSession>,
    services: Arc<RunServices>,
    path: PathBuf,
    local: String,
    right: Right,
    noted: Noted,
}

impl AgentJob {
    async fn options(&self) -> Result<CompanionAgentOptions> {
        options(&self.session, Arc::clone(&self.services), &self.path, false).await
    }

    async fn shown(&self, task: &CompanionAgentTask) -> Result<CompanionAgentOptions> {
        require_text(task)?;
        let options = self.options().await?;
        require_place(&options.place)?;
        let listed = options
            .branches
            .iter()
            .any(|branch| branch.name == task.branch && branch.head == task.branch_head);
        if options.stamp != task.stamp || !listed {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        if !options.ready {
            return Err(rejected(CompanionRejection::AgentSetupNeeded));
        }
        Ok(options)
    }

    fn require_still(&self, options: &CompanionAgentOptions) -> Result<CompanionDevice> {
        if place(&self.services, &self.local)? != options.place {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        self.right.require()
    }

    fn admitted(&self, revision: u64) -> impl Fn(u64) -> Result<()> {
        move |current| {
            self.right.require()?;
            if current == revision {
                return Ok(());
            }
            Err(rejected(CompanionRejection::StateChanged))
        }
    }

    fn note(&self, outcome: CompanionOutcome) {
        if self.noted.set(outcome).is_err() {
            tracing::debug!("a second outcome of one phone action is not kept");
        }
    }

    async fn start_run(&self, task: CompanionAgentTask, key: Option<String>) -> Result<()> {
        let options = self.shown(&task).await?;
        let account = match key {
            Some(key) => Some(self.account(&options, &key)?),
            None => None,
        };
        let brief = RunBrief {
            title: task.title.trim(),
            instructions: &task.instructions,
            account: account.as_ref(),
        };
        let start = AgentTaskStart {
            path: self.path.clone(),
            base_branch: Some(&task.branch),
            review: None,
            brief,
        };
        let mut request = agent_task_request(&self.session, &self.services, start).await?;
        let phone = self.require_still(&options)?;
        let name = bounded_line(&phone.name, MAX_ORIGIN_NAME_CHARACTERS);
        request.provider = Some(format!("{COMPANION_RUN_ORIGIN}{name}"));
        let run_id = request.run_id;
        if let Err(error) = submit_agent_run(&self.services, request).await {
            match self.services.get(run_id).await {
                Ok(_) => tracing::warn!(code = error.code(), "a phone run started with an error"),
                Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => {
                    return Err(error);
                }
                Err(_) => return Err(rejected(CompanionRejection::OutcomeUnknown)),
            }
        }
        self.note(CompanionOutcome::RunStarted { run_id });
        Ok(())
    }

    fn account(&self, options: &CompanionAgentOptions, key: &str) -> Result<AccountId> {
        let gone = || rejected(CompanionRejection::StateChanged);
        if !options.accounts.iter().any(|account| account.key == key) {
            return Err(gone());
        }
        let registry = self.session.store().load_configured_account_registry()?;
        run_account_profiles(&registry)
            .find(|account| account_key(&account.id) == key)
            .map(|account| account.id.clone())
            .ok_or_else(gone)
    }

    async fn start_flow(&self, task: CompanionAgentTask, flow: String, version: u32) -> Result<()> {
        let options = self.shown(&task).await?;
        let listed = options
            .flows
            .iter()
            .find(|held| held.id == flow && held.version == version)
            .ok_or_else(|| rejected(CompanionRejection::StateChanged))?;
        if listed.on_computer {
            return Err(rejected(CompanionRejection::AgentSetupNeeded));
        }
        let package = FlowPackage {
            repository_path: self.local.clone(),
            title: task.title.trim().to_owned(),
            brief: task.instructions.trim().to_owned(),
            target_branch: task.branch,
            plan: None,
            multiplan_approval: None,
        };
        let guest = installed_check_guest(self.services.as_ref(), &self.local)?;
        let store = self.session.store();
        let runner = live_flow_runner(
            Arc::clone(&self.services),
            Arc::clone(&store),
            guest,
            self.session.repository_scope(),
        );
        let service = FlowService::new(store, runner);
        self.require_still(&options)?;
        let execution = service.start_remote(flow, version, package, None).await?;
        self.note(CompanionOutcome::FlowStarted { execution: execution.id });
        Ok(())
    }

    async fn run_of_repository(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let run = self.services.get(run_id).await?;
        let common = self.session.granted_common(&self.path)?;
        if Path::new(&run.repository_id) != common {
            return Err(rejected(CompanionRejection::RepositoryUnknown));
        }
        if run.revision != revision {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        Ok(run)
    }

    async fn pause(&self, run_id: AgentRunId, revision: u64) -> Result<()> {
        self.run_of_repository(run_id, revision).await?;
        self.right.require()?;
        let admitted = self.admitted(revision);
        let paused = run_host::pause(&self.services, run_id, revision, admitted).await;
        paused.map(drop).map_err(after_check)
    }

    async fn resume(&self, run_id: AgentRunId, revision: u64) -> Result<()> {
        self.run_of_repository(run_id, revision).await?;
        require_place(&place(&self.services, &self.local)?)?;
        self.right.require()?;
        let admitted = self.admitted(revision);
        let resumed = run_host::resume(&self.services, run_id, revision, admitted).await;
        resumed.map(drop).map_err(after_check)
    }
}

impl CompanionHost {
    pub(super) async fn change_agents(
        &self,
        write: CompanionAgentWrite,
        right: Right,
        noted: Noted,
        target: &mut String,
    ) -> Result<Work> {
        let repository = self.repository(&write.repository)?;
        let shown = self.repository_name(&write.repository)?;
        let local = repository
            .path
            .to_str()
            .ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?
            .to_owned();
        let job = AgentJob {
            session: Arc::clone(&self.session),
            services: (self.runs)()?,
            path: repository.path,
            local,
            right,
            noted,
        };
        let work: Work = match write.work {
            CompanionAgentWork::StartRun { task, account } => {
                Box::pin(async move { job.start_run(task, account).await })
            }
            CompanionAgentWork::StartFlow { task, flow, version } => {
                let name = self.session.store().get_flow(flow.clone()).await?.summary.name;
                let title = &task.title;
                *target = text(&format!(
                    "{COMPANION_AGENT_START_TARGET} {shown} flow {name:?} {title:?}"
                ));
                Box::pin(async move { job.start_flow(task, flow, version).await })
            }
            CompanionAgentWork::PauseRun { run_id, revision } => {
                Box::pin(async move { job.pause(run_id, revision).await })
            }
            CompanionAgentWork::ResumeRun { run_id, revision } => {
                Box::pin(async move { job.resume(run_id, revision).await })
            }
            CompanionAgentWork::StopFlow { execution, revision } => {
                let held = self.flow_of(&write.repository, &execution).await?;
                *target = text(&format!("{shown} stop flow {:?}", held.definition.name));
                self.flow_step(execution, revision, FlowStep::Stop, job.right).await?
            }
            CompanionAgentWork::ResumeFlow { execution, revision } => {
                let held = self.flow_of(&write.repository, &execution).await?;
                *target = text(&format!("{shown} resume flow {:?}", held.definition.name));
                if held.state != FlowExecutionState::Interrupted {
                    return Err(rejected(CompanionRejection::StateChanged));
                }
                require_place(&place(&job.services, &job.local)?)?;
                self.flow_step(execution, revision, FlowStep::Resume, job.right).await?
            }
        };
        Ok(Box::pin(async move { work.await.map_err(agent_refusal) }))
    }

    async fn flow_of(&self, repository: &str, execution: &str) -> Result<FlowExecution> {
        let current = self.session.store().get_flow_execution(execution.to_owned()).await?;
        if self.repository_of(&current).as_deref() != Some(repository) {
            return Err(rejected(CompanionRejection::RepositoryUnknown));
        }
        Ok(current)
    }
}

impl RepositoryReader {
    pub(super) async fn agent_options(
        &self,
        services: Arc<RunServices>,
        executions_only: bool,
    ) -> Result<CompanionReply> {
        let path = &self.repository.path;
        let options = options(&self.session, services, path, executions_only).await?;
        Ok(CompanionReply::AgentOptions { options })
    }
}

pub fn flow_starters(store: &SqlStore) -> Result<HashMap<String, String>> {
    let logged = store::list_companion_actions(store, None)?;
    Ok(logged
        .into_iter()
        .filter_map(|record| match record.outcome {
            CompanionOutcome::FlowStarted { execution } => Some((execution, record.name)),
            CompanionOutcome::Started
            | CompanionOutcome::Done
            | CompanionOutcome::Failed { .. }
            | CompanionOutcome::Noted { .. }
            | CompanionOutcome::RunStarted { .. } => None,
        })
        .collect())
}

pub(super) fn after_check(error: Error) -> Error {
    let reason = match &error {
        Error::Companion { .. } => return error,
        Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }
        | Error::Flow { reason: FlowRejection::ExecutionChanged } => {
            CompanionRejection::StateChanged
        }
        _ => CompanionRejection::OutcomeUnknown,
    };
    tracing::warn!(code = error.code(), "a phone agent control ended with an error");
    rejected(reason)
}

pub(super) fn agent_refusal(error: Error) -> Error {
    let reason = match &error {
        Error::Companion { .. } => return error,
        Error::AgentRun {
            reason: AgentRunError::RunsNotAllowed { .. } | AgentRunError::ChoiceRequired { .. },
        } => CompanionRejection::AgentChoiceNeeded,
        Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { .. } } => {
            CompanionRejection::AgentConfirmationNeeded
        }
        Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } }
        | Error::RepositoryLeaseBusy { .. } => CompanionRejection::RepositoryBusy,
        Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::Starting } => {
            CompanionRejection::HostStarting
        }
        Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::StoreBusy } => {
            CompanionRejection::HostBusy
        }
        Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }
        | Error::Flow { reason: FlowRejection::ExecutionChanged } => {
            CompanionRejection::StateChanged
        }
        error if needs_setup(error) => CompanionRejection::AgentSetupNeeded,
        _ => CompanionRejection::HostRefused,
    };
    tracing::warn!(code = error.code(), "a phone agent action was refused");
    rejected(reason)
}

fn needs_setup(error: &Error) -> bool {
    matches!(
        error,
        Error::MicroVmRefused { .. }
            | Error::AgentRun {
                reason: AgentRunError::ModelRequired
                    | AgentRunError::PoolCooling
                    | AgentRunError::PoolNoAccounts
                    | AgentRunError::AntigravityTermsUnconfirmed
                    | AgentRunError::VmSignInRequired { .. }
                    | AgentRunError::VmSignInsInUse { .. }
                    | AgentRunError::AccountCredentialUnavailable
                    | AgentRunError::SubscriptionRefreshFailed
                    | AgentRunError::IsolationUnavailable { .. }
            }
    )
}

fn require_text(task: &CompanionAgentTask) -> Result<()> {
    let title = task.title.trim();
    let unseen = |held: char| held.is_control() || is_invisible_format(held);
    let instructions = task.instructions.trim();
    let hidden =
        |held: char| is_bidi_control(held) || held.is_control() && !matches!(held, '\n' | '\t');
    if title.is_empty()
        || title.len() > MAX_AUTHOR_TITLE_BYTES
        || title.chars().any(unseen)
        || instructions.is_empty()
        || instructions.chars().any(hidden)
    {
        return Err(rejected(CompanionRejection::MessageInvalid));
    }
    Ok(())
}

fn require_place(place: &CompanionAgentPlace) -> Result<()> {
    match place {
        CompanionAgentPlace::Computer | CompanionAgentPlace::MicroVm => Ok(()),
        CompanionAgentPlace::NotAllowed | CompanionAgentPlace::NotChosen => {
            Err(rejected(CompanionRejection::AgentChoiceNeeded))
        }
    }
}

fn place(services: &RunServices, local: &str) -> Result<CompanionAgentPlace> {
    Ok(match services.repository_choice(local)? {
        None => CompanionAgentPlace::NotChosen,
        Some(RepositoryAgentChoice::NotAllowed) => CompanionAgentPlace::NotAllowed,
        Some(RepositoryAgentChoice::OnThisComputer) => CompanionAgentPlace::Computer,
        Some(RepositoryAgentChoice::InMicroVm) => CompanionAgentPlace::MicroVm,
    })
}

fn account_key(id: &AccountId) -> String {
    encode_hex(&digest(id.as_str().as_bytes()))
}

fn listed_accounts(registry: &AccountRegistry) -> Result<Vec<CompanionAgentAccount>> {
    let antigravity = antigravity::availability(&app_data_dir()?)?;
    Ok(run_account_profiles(registry)
        .filter(|account| match account.tool {
            AccountToolKind::ClaudeCode | AccountToolKind::Codex => true,
            AccountToolKind::Antigravity => antigravity == AntigravityAvailability::Ready,
        })
        .take(MAX_AGENT_ACCOUNTS)
        .map(|account| CompanionAgentAccount {
            key: account_key(&account.id),
            name: text(&account.label),
            paid_by_key: account.paid_by_key(),
        })
        .collect())
}

async fn listed_flows(
    session: &DashboardSession,
    services: &Arc<RunServices>,
    local: &str,
) -> Result<(Vec<CompanionAgentFlow>, usize)> {
    let store = session.store();
    let mut flows = Vec::new();
    let mut summaries = flow_library::list(&store).await?;
    summaries.retain(|held| !held.archived);
    let count = summaries.len();
    for summary in summaries.into_iter().take(MAX_AGENT_FLOWS) {
        let record = store.get_flow(summary.id.clone()).await?;
        let (version, on_computer, paid_by_key) = match record.versions.into_iter().last() {
            Some(latest) => {
                let (services, path) = (Arc::clone(services), local.to_owned());
                let preflight = run_blocking(COMPANION_OPERATION, move || {
                    services.flow_isolation_preflight(&latest.definition, &path)
                })
                .await;
                match preflight {
                    Ok(preflight) => {
                        (latest.number, !preflight.ready(), preflight.spending.agents > 0)
                    }
                    Err(error) if needs_setup(&error) => (latest.number, true, false),
                    Err(error) => return Err(error),
                }
            }
            None => (0, true, false),
        };
        let name = text(&summary.name);
        let id = summary.id;
        flows.push(CompanionAgentFlow { id, name, version, on_computer, paid_by_key });
    }
    Ok((flows, count))
}

async fn listed_executions(
    session: &DashboardSession,
    path: &Path,
) -> Result<(Vec<CompanionFlowExecution>, usize)> {
    let common = session.granted_common(path)?;
    let mut executions = Vec::new();
    let mut count = 0;
    for execution in flow_service::list_live_executions(&session.store()).await? {
        let interrupted = match execution.state {
            FlowExecutionState::Interrupted => true,
            FlowExecutionState::Unavailable
            | FlowExecutionState::Running
            | FlowExecutionState::WaitingReview
            | FlowExecutionState::WaitingDelivery
            | FlowExecutionState::WaitingGateRetry
            | FlowExecutionState::NeedsAttention => false,
            FlowExecutionState::Completed
            | FlowExecutionState::Rejected
            | FlowExecutionState::Stopped => continue,
        };
        let repository = Path::new(&execution.package.repository_path);
        if session.granted_common(repository).ok().as_ref() != Some(&common) {
            continue;
        }
        count += 1;
        if executions.len() == MAX_FLOW_EXECUTIONS {
            continue;
        }
        executions.push(CompanionFlowExecution {
            execution: execution.id,
            revision: execution.revision,
            interrupted,
            flow: text(&execution.definition.name),
            title: text(&execution.package.title),
        });
    }
    Ok((executions, count))
}

async fn options(
    session: &DashboardSession,
    services: Arc<RunServices>,
    path: &Path,
    executions_only: bool,
) -> Result<CompanionAgentOptions> {
    let local =
        path.to_str().ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?.to_owned();
    let place = place(&services, &local)?;
    let (executions, execution_count) = listed_executions(session, path).await?;
    let choice = match place {
        CompanionAgentPlace::Computer if !executions_only => RepositoryAgentChoice::OnThisComputer,
        CompanionAgentPlace::MicroVm if !executions_only => RepositoryAgentChoice::InMicroVm,
        CompanionAgentPlace::Computer
        | CompanionAgentPlace::MicroVm
        | CompanionAgentPlace::NotAllowed
        | CompanionAgentPlace::NotChosen => {
            return Ok(CompanionAgentOptions {
                place,
                ready: false,
                accounts: Vec::new(),
                automatic_paid_by_key: false,
                branches: Vec::new(),
                branch_count: 0,
                flows: Vec::new(),
                flow_count: 0,
                executions,
                execution_count,
                stamp: String::new(),
            });
        }
    };
    let mut held =
        session.read(path.to_path_buf(), ReadOperation::Branches {}).await?.into_branches()?;
    held.sort_by_key(|branch| !branch.is_head);
    held.retain(|branch| {
        matches!(branch.kind, RefKind::LocalBranch) && text(&branch.name) == branch.name
    });
    let branch_count = held.len();
    let branches = held
        .into_iter()
        .take(MAX_AGENT_BRANCHES)
        .map(|branch| CompanionAgentBranch {
            name: branch.name,
            head: branch.target_sha,
            current: branch.is_head,
        })
        .collect();
    let store = session.store();
    let registry = store.load_configured_account_registry()?;
    let accounts = listed_accounts(&registry)?;
    let automatic_paid_by_key = automatic_may_pay_by_key(&registry);
    let (flows, flow_count) = listed_flows(session, &services, &local).await?;
    let status = agent_settings_status(&app_data_dir()?, Some(choice)).await?;
    let ready = agent_setup_gaps(&registry, &status, Some(choice)).await?.is_empty();
    let stated = format!("{place:?}{accounts:?}{automatic_paid_by_key}{flows:?}");
    Ok(CompanionAgentOptions {
        place,
        ready,
        accounts,
        automatic_paid_by_key,
        branches,
        branch_count,
        flows,
        flow_count,
        executions,
        execution_count,
        stamp: encode_hex(&digest(stated.as_bytes())),
    })
}
