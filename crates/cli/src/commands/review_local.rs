use std::path::PathBuf;
use std::sync::Arc;

use clap::Subcommand;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{AgentRunError, Error};
use shared_types::local_agent_review::{
    ListLocalAgentReviewsRequest, LocalAgentReviewAvailability, LocalAgentReviewListOutcome,
    LocalAgentReviewOutcome, LocalAgentSuggestionOutcome, SettleLocalAgentSuggestionRequest,
    StartLocalAgentReviewRequest,
};
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, GetLatestLocalCheckRunRequest,
    MergeLocalPullRequestRequest, ReadLocalPullRequestDiffRequest, ResolveLocalReviewThreadRequest,
    RunLocalChecksRequest,
};
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::agent_tooling::{
    AgentToolingService, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::jobs::{GitScheduler, MutationInterruption};
use workspace_runtime::local_agent_review::{self, LocalReviewer, PreparedLocalAgentReview};
use workspace_runtime::local_checks::{BackendGuest, LocalCheckGuest};
use workspace_runtime::local_review_quality;
use workspace_runtime::repository_scope::RepositoryAdmission;

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;

const INVALID_REQUEST: &str = "local review request is invalid";
const REPOSITORY_MISMATCH: &str = "local review request targets a different repository";
const REPOSITORY_PATH_INVALID: &str = "repository path is not UTF-8";
const LOCAL_CHECK_VM_UNAVAILABLE: &str = "local check microVM unavailable";
const RESOURCE_DIR_ENV: &str = "GITVANE_RESOURCE_DIR";
const GUEST_MANIFEST: &str = "guest-image/manifest.json";
const MACOS_RESOURCES: &str = "../Resources";
const HUMAN_OUTPUT_BYTES: usize = 32_768;
const ADVANCE_COMMAND: &str = "review.local.advance";
const MERGE_COMMAND: &str = "review.local.merge";
const DIFF_COMMAND: &str = "review.local.diff";
const THREAD_RESOLVE_COMMAND: &str = "review.local.thread-resolve";
const CHECK_RUN_COMMAND: &str = "review.local.check.run";
const CHECK_LATEST_COMMAND: &str = "review.local.check.latest";
const AGENT_CAPABILITY_COMMAND: &str = "review.local.agent.capability";
const AGENT_START_COMMAND: &str = "review.local.agent.start";
const AGENT_LIST_COMMAND: &str = "review.local.agent.list";
const AGENT_SETTLE_COMMAND: &str = "review.local.agent.settle";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum LocalCommand {
    #[command(about = "Advance a local pull request head from a JSON request")]
    Advance {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
    #[command(about = "Merge a local pull request after checks and review gates")]
    Merge {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
    #[command(about = "Read the pinned diff of a local pull request")]
    Diff {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
    #[command(about = "Resolve or reopen a local review thread")]
    ThreadResolve {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
    #[command(about = "Run or inspect local checks")]
    Check {
        #[command(subcommand)]
        command: CheckCommand,
    },
    #[command(about = "Run and inspect local agent reviews")]
    Agent {
        #[command(subcommand)]
        command: AgentReviewCommand,
    },
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum CheckCommand {
    #[command(about = "Run configured local checks")]
    Run {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
        #[arg(long, value_name = "DIRECTORY", help = "Directory containing host resources")]
        resource_dir: Option<PathBuf>,
    },
    #[command(about = "Read the latest local check run")]
    Latest {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum AgentReviewCommand {
    #[command(about = "Show whether an isolated local reviewer is available")]
    Capability {
        #[arg(long, value_name = "DIRECTORY", help = "Directory containing host resources")]
        resource_dir: Option<PathBuf>,
    },
    #[command(about = "Start a local agent review")]
    Start {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
        #[arg(long, value_name = "DIRECTORY", help = "Directory containing host resources")]
        resource_dir: Option<PathBuf>,
    },
    #[command(about = "List local agent reviews")]
    List {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
    #[command(about = "Accept or reject a local agent suggestion")]
    Settle {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
}

#[derive(Serialize)]
struct OperationResult<'a, T: Serialize> {
    operation: &'static str,
    data: &'a T,
}

fn output<T: Serialize>(
    command: &'static str,
    operation: &'static str,
    value: &T,
) -> Result<Output, Failure> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let text = views::bounded_report(&text, HUMAN_OUTPUT_BYTES);
    Output::new(command, &OperationResult { operation, data: value }, text)
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
enum UnavailableOutcome {
    Unavailable(LocalAgentReviewAvailability),
}

fn output_unavailable(command: &'static str, operation: &'static str) -> Result<Output, Failure> {
    output(
        command,
        operation,
        &UnavailableOutcome::Unavailable(LocalAgentReviewAvailability::RepositoryUnavailable),
    )
}

pub fn output_admitted<T: Serialize>(
    local: &Local,
    admission: &RepositoryAdmission,
    command: &'static str,
    operation: &'static str,
    result: Result<T, Failure>,
) -> Result<Output, Failure> {
    if let Err(error) = local.scope().validate_repository_admission(admission) {
        unavailable_repository_admission(error)?;
        return output_unavailable(command, operation);
    }
    output(command, operation, &result?)
}

fn parse<T: DeserializeOwned>(value: &str) -> Result<T, Error> {
    let mut deserializer = serde_json::Deserializer::from_str(value);
    let request = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_REQUEST}: {error}") })?;
    deserializer
        .end()
        .map_err(|error| Error::Validation { reason: format!("{INVALID_REQUEST}: {error}") })?;
    Ok(request)
}

fn repository(local: &Local) -> Result<&str, Error> {
    local
        .path()
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() })
}

fn check_repository(local: &Local, requested: &str) -> Result<(), Error> {
    let requested = std::path::Path::new(requested)
        .canonicalize()
        .map_err(|_| Error::RepositoryPathUnavailable { path: requested.into() })?;
    if requested.as_path() != local.path() {
        return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() });
    }
    Ok(())
}

fn sql() -> Result<Arc<store::SqlStore>, Error> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

fn resource_directory(explicit: Option<PathBuf>) -> Option<PathBuf> {
    if explicit.is_some() {
        return explicit;
    }
    if let Some(path) = std::env::var_os(RESOURCE_DIR_ENV).filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let executable = std::env::current_exe().ok()?;
    let parent = executable.parent()?;
    if parent.join(GUEST_MANIFEST).is_file() {
        return Some(parent.to_path_buf());
    }
    let resources = parent.join(MACOS_RESOURCES);
    if resources.join(GUEST_MANIFEST).is_file() {
        return Some(resources);
    }
    None
}

fn services(
    local: &Local,
    store: Arc<store::SqlStore>,
    resource_dir: Option<PathBuf>,
) -> Result<Arc<RunServices>, Error> {
    let root = data_dir::app_data_dir()?;
    let scope = local.scope();
    let scheduler = GitScheduler::default();
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    let tooling = AgentToolingService::new(Arc::clone(&scope), Arc::clone(&store), source);
    let mcp_host = Arc::new(gitvane_core::agent_mcp_host::WorkspaceMcpHost::new(
        tooling.tooling(),
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&store),
        None,
    ));
    let leases = agents::LeaseService::new(
        DEFAULT_RUN_CAPACITY,
        Arc::new(agents::SystemLeaseClock::default()),
    )
    .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let (services, _) = gitvane_core::agent_run_setup::initialize_run_services(
        store,
        &root,
        resource_directory(resource_dir).as_deref(),
        scope,
        scheduler,
        Arc::new(leases),
        mcp_host,
        None,
    )?;
    Ok(Arc::new(services.as_ref().clone().with_owned_command_runs()))
}

fn review_admission_unavailability(error: Error) -> Result<LocalAgentReviewAvailability, Failure> {
    match error {
        Error::Validation { .. } => Ok(LocalAgentReviewAvailability::RepositoryUnavailable),
        Error::LeaseSettlement { primary, cleanup, .. } => {
            review_admission_unavailability(*primary)?;
            review_admission_unavailability(*cleanup)
        }
        other => match local_agent_review::admission_unavailability(&other) {
            Some(reason) => Ok(reason),
            None => Err(other.into()),
        },
    }
}

fn unavailable_review_admission(error: Error) -> Result<LocalAgentReviewOutcome, Failure> {
    Ok(LocalAgentReviewOutcome::Unavailable(review_admission_unavailability(error)?))
}

fn unavailable_repository_admission(error: Error) -> Result<(), Failure> {
    review_admission_unavailability(error).map(|_| ())
}

fn admitted_review_repository(
    local: &Local,
    requested: &str,
) -> Result<Option<RepositoryAdmission>, Failure> {
    if let Err(error) = check_repository(local, requested) {
        return match error {
            Error::RepositoryPathUnavailable { .. } => Ok(None),
            other => Err(other.into()),
        };
    }
    let scope = local.scope();
    let admission = match scope.admit(local.path()) {
        Ok(admission) => admission,
        Err(error) => {
            unavailable_repository_admission(error)?;
            return Ok(None);
        }
    };
    if let Err(error) = scope.validate_repository_admission(&admission) {
        unavailable_repository_admission(error)?;
        return Ok(None);
    }
    Ok(Some(admission))
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum LatestCheckOutcome {
    Available(Option<shared_types::LocalCheckRun>),
    Unavailable(LocalAgentReviewAvailability),
}

pub async fn latest_admitted_local_check(
    local: &Local,
    admission: &RepositoryAdmission,
    store: &store::SqlStore,
    request: GetLatestLocalCheckRunRequest,
) -> Result<LatestCheckOutcome, Failure> {
    if let Err(error) = local.scope().validate_repository_admission(admission) {
        unavailable_repository_admission(error)?;
        return Ok(LatestCheckOutcome::Unavailable(
            LocalAgentReviewAvailability::RepositoryUnavailable,
        ));
    }
    let result = local_review_quality::latest_check(admission.common(), store, request).await?;
    match local.scope().validate_repository_admission(admission) {
        Ok(()) => Ok(LatestCheckOutcome::Available(result)),
        Err(error) => {
            unavailable_repository_admission(error)?;
            Ok(LatestCheckOutcome::Unavailable(LocalAgentReviewAvailability::RepositoryUnavailable))
        }
    }
}

fn prepare_bound_review(
    admission: &RepositoryAdmission,
    request: StartLocalAgentReviewRequest,
) -> Result<Result<PreparedLocalAgentReview, LocalAgentReviewAvailability>, Failure> {
    match admission.with_binding(|| Ok(local_agent_review::prepare_local_agent_review(request))) {
        Ok(prepared) => Ok(prepared?),
        Err(error) => Ok(Err(review_admission_unavailability(error)?)),
    }
}

fn complete_bound_review(
    admission: &RepositoryAdmission,
    operation: impl FnOnce() -> Result<LocalAgentReviewOutcome, Error>,
) -> Result<LocalAgentReviewOutcome, Failure> {
    match admission.with_binding(|| Ok(operation())) {
        Ok(outcome) => Ok(outcome?),
        Err(error) => unavailable_review_admission(error),
    }
}

pub async fn start_admitted_local_agent_review(
    local: &Local,
    reviewer: &dyn LocalReviewer,
    store: Arc<store::SqlStore>,
    mut request: StartLocalAgentReviewRequest,
) -> Result<LocalAgentReviewOutcome, Failure> {
    if let Err(error) = check_repository(local, &request.repository_path) {
        return match error {
            Error::RepositoryPathUnavailable { .. } => unavailable_review_admission(error),
            other => Err(other.into()),
        };
    }
    request.repository_path = repository(local)?.to_owned();
    let scope = local.scope();
    let admission = match scope.admit(local.path()) {
        Ok(admission) => admission,
        Err(error) => return unavailable_review_admission(error),
    };
    if let Err(error) = scope.validate_repository_admission(&admission) {
        return unavailable_review_admission(error);
    }
    let prepared = match prepare_bound_review(&admission, request)? {
        Ok(prepared) => prepared,
        Err(reason) => return Ok(LocalAgentReviewOutcome::Unavailable(reason)),
    };
    let reviewed = reviewer.review(prepared.run_request()).await;
    tokio::task::spawn_blocking(move || {
        if let Err(error) = scope.validate_repository_admission(&admission) {
            return unavailable_review_admission(error);
        }
        complete_bound_review(&admission, || {
            gitvane_core::stack_journal::block_on(local_agent_review::complete_local_agent_review(
                store.as_ref(),
                prepared,
                reviewed,
            ))
        })
    })
    .await
    .map_err(|error| Error::Ipc { detail: error.to_string() })?
}

#[cfg(all(test, unix))]
#[path = "../../tests/unit/review_local.rs"]
mod tests;

pub async fn settle_admitted_local_agent_suggestion_with<F>(
    local: &Local,
    admission: RepositoryAdmission,
    store: Arc<store::SqlStore>,
    request: SettleLocalAgentSuggestionRequest,
    operation: F,
) -> Result<LocalAgentSuggestionOutcome, Failure>
where
    F: FnOnce(
            &store::SqlStore,
            &str,
            &SettleLocalAgentSuggestionRequest,
        ) -> Result<LocalAgentSuggestionOutcome, Error>
        + Send
        + 'static,
{
    let scope = local.scope();
    let result = local
        .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
            context.checkpoint()?;
            scope.validate_repository_admission(&admission)?;
            let repository_path = path
                .to_str()
                .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() })?;
            let outcome = operation(store.as_ref(), repository_path, &request)?;
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            Ok(outcome)
        })
        .await;
    match result {
        Ok(outcome) => Ok(outcome),
        Err(Failure::Local(error)) => {
            unavailable_repository_admission(error)?;
            Ok(LocalAgentSuggestionOutcome::Unavailable(
                LocalAgentReviewAvailability::RepositoryUnavailable,
            ))
        }
        Err(error) => Err(error),
    }
}

pub async fn run(command: LocalCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    match command {
        LocalCommand::Advance { request } => {
            let request: AdvanceLocalPullRequestHeadRequest = parse(&request)?;
            let admission = match admitted_review_repository(local, &request.repository_path)? {
                Some(admission) => admission,
                None => return output_unavailable(ADVANCE_COMMAND, "advance"),
            };
            let sql = sql()?;
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(local_review_quality::advance(
                        &path,
                        sql.as_ref(),
                        request,
                        git_engine::GitEnvironmentPolicy::HonourCaller,
                    ))
                })
                .await;
            output_admitted(local, &admission, ADVANCE_COMMAND, "advance", result)
        }
        LocalCommand::Merge { request } => {
            let request: MergeLocalPullRequestRequest = parse(&request)?;
            let admission = match admitted_review_repository(local, &request.repository_path)? {
                Some(admission) => admission,
                None => return output_unavailable(MERGE_COMMAND, "merge"),
            };
            let sql = sql()?;
            let common = local.common_directory().to_path_buf();
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(local_review_quality::merge(
                        &path,
                        &common,
                        sql.as_ref(),
                        request,
                        git_engine::GitEnvironmentPolicy::HonourCaller,
                    ))
                })
                .await;
            output_admitted(local, &admission, MERGE_COMMAND, "merge", result)
        }
        LocalCommand::Diff { request } => {
            let request: ReadLocalPullRequestDiffRequest = parse(&request)?;
            let admission = match admitted_review_repository(local, &request.repository_path)? {
                Some(admission) => admission,
                None => return output_unavailable(DIFF_COMMAND, "diff"),
            };
            let result = admission
                .with_binding(|| local_review_quality::diff(local.path(), request))
                .map_err(Failure::from);
            output_admitted(local, &admission, DIFF_COMMAND, "diff", result)
        }
        LocalCommand::ThreadResolve { request } => {
            let request: ResolveLocalReviewThreadRequest = parse(&request)?;
            let admission = match admitted_review_repository(local, &request.repository_path)? {
                Some(admission) => admission,
                None => return output_unavailable(THREAD_RESOLVE_COMMAND, "threadResolve"),
            };
            let sql = sql()?;
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(local_review_quality::resolve_thread(
                        &path,
                        sql.as_ref(),
                        request,
                        git_engine::GitEnvironmentPolicy::HonourCaller,
                    ))
                })
                .await;
            output_admitted(local, &admission, THREAD_RESOLVE_COMMAND, "threadResolve", result)
        }
        LocalCommand::Check { command: CheckCommand::Run { request, resource_dir } } => {
            let request: RunLocalChecksRequest = parse(&request)?;
            let admission = match admitted_review_repository(local, &request.repository_path)? {
                Some(admission) => admission,
                None => return output_unavailable(CHECK_RUN_COMMAND, "checkRun"),
            };
            let sql = sql()?;
            let common = local.common_directory().to_path_buf();
            let data_dir = data_dir::app_data_dir()?;
            let guest = match resource_directory(resource_dir) {
                Some(resources) => match MicroVmBundle::locate(&resources, &data_dir)
                    .and_then(|bundle| bundle.worker_backend())
                {
                    Ok(backend) => Some(BackendGuest::new(backend)),
                    Err(error) => {
                        eprintln!("{LOCAL_CHECK_VM_UNAVAILABLE}: {error}");
                        None
                    }
                },
                None => None,
            };
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(local_review_quality::run_checks(
                        &path,
                        &common,
                        sql.as_ref(),
                        request,
                        guest.as_ref().map(|guest| guest as &dyn LocalCheckGuest),
                    ))
                })
                .await;
            output_admitted(local, &admission, CHECK_RUN_COMMAND, "checkRun", result)
        }
        LocalCommand::Check { command: CheckCommand::Latest { request } } => {
            let request: GetLatestLocalCheckRunRequest = parse(&request)?;
            let result = match admitted_review_repository(local, &request.repository_path)? {
                Some(admission) => {
                    let sql = sql()?;
                    latest_admitted_local_check(local, &admission, sql.as_ref(), request).await?
                }
                None => LatestCheckOutcome::Unavailable(
                    LocalAgentReviewAvailability::RepositoryUnavailable,
                ),
            };
            output(CHECK_LATEST_COMMAND, "checkLatest", &result)
        }
        LocalCommand::Agent { command: AgentReviewCommand::Capability { resource_dir } } => {
            let sql = sql()?;
            let result = services(local, sql, resource_dir)?.local_reviewer_available();
            output(AGENT_CAPABILITY_COMMAND, "agentCapability", &result)
        }
        LocalCommand::Agent { command: AgentReviewCommand::Start { request, resource_dir } } => {
            let request: StartLocalAgentReviewRequest = parse(&request)?;
            let result = if let Err(error) = check_repository(local, &request.repository_path) {
                match error {
                    Error::RepositoryPathUnavailable { .. } => unavailable_review_admission(error)?,
                    other => return Err(other.into()),
                }
            } else {
                let sql = sql()?;
                let services = services(local, Arc::clone(&sql), resource_dir)?;
                if services.local_reviewer_available() {
                    services.reconcile().await?;
                    start_admitted_local_agent_review(local, services.as_ref(), sql, request)
                        .await?
                } else {
                    LocalAgentReviewOutcome::Unavailable(
                        LocalAgentReviewAvailability::RuntimeUnavailable,
                    )
                }
            };
            output(AGENT_START_COMMAND, "agentStart", &result)
        }
        LocalCommand::Agent { command: AgentReviewCommand::List { request } } => {
            let request: ListLocalAgentReviewsRequest = parse(&request)?;
            let result: LocalAgentReviewListOutcome =
                match admitted_review_repository(local, &request.repository_path)? {
                    Some(admission) => {
                        let sql = sql()?;
                        let result =
                        workspace_runtime::local_agent_review::list_admitted_local_agent_reviews(
                            sql.as_ref(),
                            repository(local)?,
                            request.local_pull_request_id.as_str(),
                        )
                        .await?;
                        match local.scope().validate_repository_admission(&admission) {
                            Ok(()) => result,
                            Err(error) => {
                                unavailable_repository_admission(error)?;
                                LocalAgentReviewListOutcome::Unavailable(
                                    LocalAgentReviewAvailability::RepositoryUnavailable,
                                )
                            }
                        }
                    }
                    None => LocalAgentReviewListOutcome::Unavailable(
                        LocalAgentReviewAvailability::RepositoryUnavailable,
                    ),
                };
            output(AGENT_LIST_COMMAND, "agentList", &result)
        }
        LocalCommand::Agent { command: AgentReviewCommand::Settle { request } } => {
            let request: SettleLocalAgentSuggestionRequest = parse(&request)?;
            let result: LocalAgentSuggestionOutcome = match admitted_review_repository(
                local,
                &request.repository_path,
            )? {
                Some(admission) => {
                    let data_dir = data_dir::app_data_dir()?;
                    settle_admitted_local_agent_suggestion_with(
                        local,
                        admission,
                        sql()?,
                        request,
                        move |store, repository_path, request| {
                            gitvane_core::stack_journal::block_on(
                                workspace_runtime::local_agent_review::settle_serialized_local_agent_suggestion(
                                    &data_dir,
                                    store,
                                    repository_path,
                                    request,
                                ),
                            )
                        },
                    )
                    .await?
                }
                None => LocalAgentSuggestionOutcome::Unavailable(
                    LocalAgentReviewAvailability::RepositoryUnavailable,
                ),
            };
            output(AGENT_SETTLE_COMMAND, "agentSettle", &result)
        }
    }
}
