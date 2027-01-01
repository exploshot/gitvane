use std::path::PathBuf;
use std::sync::Arc;

use clap::Subcommand;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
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
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::jobs::{GitScheduler, MutationInterruption};
use workspace_runtime::local_agent_review::{self, LocalReviewer};
use workspace_runtime::local_checks::repository_check_guest;
use workspace_runtime::local_review_quality;
use workspace_runtime::repository_scope::RepositoryAdmission;

use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::{Local, Target};
use crate::views;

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
struct CapabilityReport {
    operation: &'static str,
    data: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

fn output_capability(refusal: Option<Error>) -> Result<Output, Failure> {
    let report = CapabilityReport {
        operation: "agentCapability",
        data: refusal.is_none(),
        reason: refusal.map(|refusal| refusal.to_string()),
    };
    let text = match &report.reason {
        Some(reason) => format!("{}\n{reason}", report.data),
        None => report.data.to_string(),
    };
    Output::new(AGENT_CAPABILITY_COMMAND, &report, views::bounded_report(&text, HUMAN_OUTPUT_BYTES))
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
    crate::commands::json_payload::parse(value, &copy::REVIEW_LOCAL_INVALID, None)
}

fn check_repository(local: &Local, requested: &str) -> Result<(), Error> {
    let requested = std::path::Path::new(requested)
        .canonicalize()
        .map_err(|_| Error::RepositoryPathUnavailable { path: requested.into() })?;
    if requested.as_path() != local.path() {
        return Err(Error::Validation {
            reason: copy::REVIEW_LOCAL_REPOSITORY_MISMATCH.to_owned(),
        });
    }
    Ok(())
}

fn sql() -> Result<Arc<store::SqlStore>, Error> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

fn resource_directory(explicit: Option<PathBuf>) -> Result<Option<PathBuf>, Error> {
    match explicit {
        Some(directory) => Ok(Some(directory)),
        None => gitvane_core::agent_run_setup::discover_packaged_resource_directory(),
    }
}

pub(crate) fn services(
    local: &Local,
    store: Arc<store::SqlStore>,
    resource_dir: Option<PathBuf>,
) -> Result<Arc<RunServices>, Error> {
    gitvane_core::agent_run_setup::build_local_run_services(
        store,
        local.scope(),
        GitScheduler::new(Default::default())?,
        resource_directory(resource_dir),
        None,
    )
}

fn review_admission_unavailability(error: Error) -> Result<LocalAgentReviewAvailability, Failure> {
    Ok(local_agent_review::review_unavailability(error)?)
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
            error if shared_errors::is_repository_unavailable_code(error.code()) => Ok(None),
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

pub async fn start_admitted_local_agent_review(
    local: &Local,
    reviewer: &dyn LocalReviewer,
    store: Arc<store::SqlStore>,
    request: StartLocalAgentReviewRequest,
) -> Result<LocalAgentReviewOutcome, Failure> {
    if let Err(error) = check_repository(local, &request.repository_path) {
        return match error {
            error if shared_errors::is_repository_unavailable_code(error.code()) => {
                unavailable_review_admission(error)
            }
            other => Err(other.into()),
        };
    }
    Ok(local_agent_review::start_bound_local_agent_review(
        local.scope(),
        local.path(),
        reviewer,
        store,
        request,
    )
    .await?)
}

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
                .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.to_path_buf() })?;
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
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    local_review_quality::advance(
                        &path,
                        request,
                        engine_git::GitEnvironmentPolicy::HonourCaller,
                    )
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
                        engine_git::GitEnvironmentPolicy::HonourCaller,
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
            let guest = repository_check_guest(&sql, &common, || {
                let located = resource_directory(resource_dir).and_then(|directory| {
                    directory
                        .map(|directory| {
                            gitvane_core::agent_run_setup::locate_installed_worker_backend(
                                &directory, &data_dir,
                            )
                        })
                        .transpose()
                        .map(Option::flatten)
                });
                if let Err(error) = &located {
                    eprintln!("{}: {error}", copy::REVIEW_LOCAL_VM_UNAVAILABLE);
                    return Ok(None);
                }
                located
            })?;
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(local_review_quality::run_checks(
                        &path,
                        &common,
                        sql.as_ref(),
                        request,
                        guest.as_deref(),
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
            let refusal = services(local, sql, resource_dir)?
                .local_reviewer_refusal(local.repository_path()?)?;
            output_capability(refusal)
        }
        LocalCommand::Agent { command: AgentReviewCommand::Start { request, resource_dir } } => {
            let request: StartLocalAgentReviewRequest = parse(&request)?;
            let result = if let Err(error) = check_repository(local, &request.repository_path) {
                match error {
                    error if shared_errors::is_repository_unavailable_code(error.code()) => {
                        unavailable_review_admission(error)?
                    }
                    other => return Err(other.into()),
                }
            } else {
                let sql = sql()?;
                let services = services(local, Arc::clone(&sql), resource_dir)?;
                if services.local_reviewer_available(&request.repository_path)? {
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
                            local.repository_path()?,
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
            let result: LocalAgentSuggestionOutcome =
                match admitted_review_repository(local, &request.repository_path)? {
                    Some(admission) => {
                        let store = sql()?;
                        match local_agent_review::hold_suggestion_settlement(
                            &data_dir::app_data_dir()?,
                        )
                        .await
                        {
                            Some(_settlement) => {
                                settle_admitted_local_agent_suggestion_with(
                                    local,
                                    admission,
                                    store,
                                    request,
                                    |store, repository_path, request| {
                                        gitvane_core::stack_journal::block_on(
                                        local_agent_review::settle_admitted_local_agent_suggestion(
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
                                LocalAgentReviewAvailability::StorageUnavailable,
                            ),
                        }
                    }
                    None => LocalAgentSuggestionOutcome::Unavailable(
                        LocalAgentReviewAvailability::RepositoryUnavailable,
                    ),
                };
            output(AGENT_SETTLE_COMMAND, "agentSettle", &result)
        }
    }
}
