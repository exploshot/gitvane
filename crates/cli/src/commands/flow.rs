use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use clap::Subcommand;
use shared_errors::{Error, FlowRejection};
use shared_types::agent_runtime::validate_agent_run_repository_path;
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowNode, FlowNodeState, FlowPackage,
};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flows;
use workspace_runtime::local_checks::{BackendGuest, LocalCheckGuest};

use crate::GlobalArgs;
use crate::commands::review_local;
use crate::reply::{Failure, Output};
use crate::target::Target;

const FLOW_LIST: &str = "flow.list";
const FLOW_SHOW: &str = "flow.show";
const FLOW_VALIDATE: &str = "flow.validate";
const FLOW_SIMULATE: &str = "flow.simulate";
const FLOW_IMPORT: &str = "flow.import";
const FLOW_EXPORT: &str = "flow.export";
const FLOW_CREATE: &str = "flow.create";
const FLOW_DUPLICATE: &str = "flow.duplicate";
const FLOW_ARCHIVE: &str = "flow.archive";
const FLOW_RESTORE: &str = "flow.restore";
const FLOW_SAVE_DRAFT: &str = "flow.save-draft";
const FLOW_SAVE_VERSION: &str = "flow.save-version";
const FLOW_PARSE: &str = "flow.parse";
const FLOW_RENDER: &str = "flow.render";
const FLOW_RUN_START: &str = "flow.run.start";
const FLOW_RUN_LIST: &str = "flow.run.list";
const FLOW_RUN_FOR_RUN: &str = "flow.run.for-run";
const FLOW_RUN_STATUS: &str = "flow.run.status";
const FLOW_RUN_APPROVE: &str = "flow.run.approve";
const FLOW_RUN_REJECT: &str = "flow.run.reject";
const FLOW_RUN_RESUME: &str = "flow.run.resume";
const FLOW_RUN_STOP: &str = "flow.run.stop";
const PACKAGE_INVALID: &str = "flow execution package is invalid";
const PACKAGE_TOO_LARGE: &str = "flow execution package exceeds the size limit";
const MAX_PACKAGE_JSON_BYTES: usize = 8 * 1024 * 1024;
const REMOTE_FLOW_POLL_INTERVAL: Duration = Duration::from_millis(200);
const REMOTE_FLOW_ARGUMENTS: &str =
    "remote flows require --remote and --grant without --repo or --daemon";
const REMOTE_FLOW_COMMAND: &str = "flow command is unavailable for remote repositories";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FlowCommand {
    #[command(about = "List saved flows")]
    List,
    #[command(about = "Show a saved flow")]
    Show {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Create a flow from YAML")]
    Create {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Duplicate a saved flow")]
    Duplicate {
        #[arg(help = "Source flow identifier")]
        id: String,
        #[arg(help = "New flow identifier")]
        new_id: String,
        #[arg(help = "New flow name")]
        name: String,
    },
    #[command(about = "Archive a flow")]
    Archive {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Restore an archived flow")]
    Restore {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Save a flow draft from YAML")]
    SaveDraft {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Save a version of a flow")]
    SaveVersion {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Parse flow YAML")]
    Parse {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Render flow YAML")]
    Render {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Validate flow YAML")]
    Validate {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Simulate a saved flow")]
    Simulate {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long = "choice", help = "Node outcome as NODE=OUTCOME")]
        choices: Vec<String>,
    },
    #[command(about = "Import flow YAML")]
    Import {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Export a saved flow as YAML")]
    Export {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long, help = "Saved version to export")]
        version: Option<u32>,
    },
    #[command(about = "Manage flow executions")]
    Run {
        #[command(subcommand)]
        command: FlowRunCommand,
    },
    #[command(about = "Start a flow execution")]
    Start {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long, help = "Saved flow version")]
        version: u32,
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "Execution package JSON")]
        package: String,
    },
    #[command(about = "Show flow execution status")]
    Status {
        #[arg(help = "Flow execution identifier")]
        id: String,
    },
    #[command(about = "Approve a flow execution")]
    Approve {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
    #[command(about = "Reject a flow execution")]
    Reject {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
    #[command(about = "Stop a flow execution")]
    Stop {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FlowRunCommand {
    #[command(about = "List executions for a flow")]
    List {
        #[arg(help = "Flow identifier")]
        flow_id: String,
    },
    #[command(about = "Find the flow execution for an agent run")]
    ForRun {
        #[arg(help = "Agent run identifier")]
        run_id: String,
    },
    #[command(about = "Start a flow execution")]
    Start {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long, help = "Saved flow version")]
        version: u32,
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "Execution package JSON")]
        package: String,
    },
    #[command(about = "Show flow execution status")]
    Status {
        #[arg(help = "Flow execution identifier")]
        id: String,
    },
    #[command(about = "Approve a flow execution")]
    Approve {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
    #[command(about = "Reject a flow execution")]
    Reject {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
    #[command(about = "Resume a flow execution")]
    Resume {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
    #[command(about = "Stop a flow execution")]
    Stop {
        #[arg(help = "Flow execution identifier")]
        id: String,
        #[arg(long, help = "Expected execution revision")]
        revision: u64,
    },
}

fn flow_error(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn read_yaml(path: &Path) -> Result<String, Error> {
    let bytes = std::fs::read(path).map_err(|error| Error::Ipc { detail: error.to_string() })?;
    if bytes.len() > flows::MAX_FLOW_YAML_BYTES {
        return Err(flow_error(FlowRejection::Yaml));
    }
    String::from_utf8(bytes).map_err(|_| flow_error(FlowRejection::Yaml))
}

fn parse_choices(values: &[String]) -> Result<BTreeMap<String, String>, Error> {
    let mut choices = BTreeMap::new();
    for value in values {
        let (node, outcome) =
            value.split_once('=').ok_or_else(|| flow_error(FlowRejection::SimulationChoice))?;
        if node.is_empty()
            || outcome.is_empty()
            || choices.insert(node.to_owned(), outcome.to_owned()).is_some()
        {
            return Err(flow_error(FlowRejection::SimulationChoice));
        }
    }
    Ok(choices)
}

fn connection() -> Result<store::SqlStore, Error> {
    let directory = crate::data_dir::app_data_dir()?;
    store::open_peer_sql_store(&directory)
}

struct UnavailableRunner {
    repository_missing: bool,
}

impl FlowNodeRunner for UnavailableRunner {
    fn admit_repository(&self, repository_path: &str) -> shared_errors::Result<()> {
        if self.repository_missing {
            return Err(Error::RepositoryPathUnavailable { path: PathBuf::from(repository_path) });
        }
        Ok(())
    }

    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            if self.repository_missing {
                return Err(Error::RepositoryPathUnavailable {
                    path: PathBuf::from(&execution.package.repository_path),
                });
            }
            Err(flow_error(FlowRejection::ExecutionUnavailable))
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if self.repository_missing {
                return Err(Error::RepositoryPathUnavailable {
                    path: PathBuf::from(&execution.package.repository_path),
                });
            }
            Err(flow_error(FlowRejection::ExecutionUnavailable))
        })
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if self.repository_missing {
                return Err(Error::RepositoryPathUnavailable {
                    path: PathBuf::from(&execution.package.repository_path),
                });
            }
            Err(flow_error(FlowRejection::ExecutionUnavailable))
        })
    }
}

fn parse_package(value: &str) -> Result<FlowPackage, Error> {
    if value.len() > MAX_PACKAGE_JSON_BYTES {
        return Err(Error::Validation { reason: PACKAGE_TOO_LARGE.to_owned() });
    }
    serde_json::from_str(value)
        .map_err(|error| Error::Validation { reason: format!("{PACKAGE_INVALID}: {error}") })
}

fn execution_output(command: &'static str, execution: &FlowExecution) -> Result<Output, Failure> {
    let mut text = format!("{}\t{:?}\tr{}", execution.id, execution.state, execution.revision);
    if command == FLOW_RUN_STATUS
        && execution.state == FlowExecutionState::Unavailable
        && let Some(node) = execution.nodes.iter().find(|node| {
            node.node_id == execution.current_node_id && node.state == FlowNodeState::Failed
        })
    {
        let reason = execution
            .events
            .iter()
            .rev()
            .find(|event| {
                event.node_id == node.node_id
                    && event.attempt == node.attempts
                    && event.state == FlowNodeState::Failed
            })
            .and_then(|event| event.outcome.as_deref());
        if let Some(reason) = reason {
            text.push_str(&format!(
                "\t{}\t{}",
                crate::output::terminal_safe_field(&node.node_id),
                crate::output::terminal_safe_field(reason)
            ));
        }
    }
    text.push('\n');
    Output::new(command, execution, text)
}

async fn live_runner(
    store: Arc<store::SqlStore>,
    repository_path: &str,
) -> Result<Arc<dyn FlowNodeRunner>, Failure> {
    let global = GlobalArgs { repo: Some(PathBuf::from(repository_path)), ..GlobalArgs::default() };
    let target = Target::open(&global).await?;
    let result = async {
        let local = target.local()?;
        let runs = review_local::services(local, Arc::clone(&store), None)
            .map_err(|_| flow_error(FlowRejection::ExecutionUnavailable))?;
        let root = crate::data_dir::app_data_dir()?;
        let resource_dir = gitvane_core::agent_run_setup::discover_packaged_resource_directory()
            .map_err(|_| flow_error(FlowRejection::ExecutionUnavailable))?;
        let backend = resource_dir
            .map(|directory| {
                gitvane_core::agent_run_setup::locate_installed_worker_backend(&directory, &root)
            })
            .transpose()
            .map_err(|_| flow_error(FlowRejection::ExecutionUnavailable))?
            .flatten();
        let guest =
            backend.map(|backend| Arc::new(BackendGuest::new(backend)) as Arc<dyn LocalCheckGuest>);
        Ok(Arc::new(LiveFlowRunner::new(runs, store, guest).with_repository_scope(local.scope()))
            as Arc<dyn FlowNodeRunner>)
    }
    .await;
    Failure::settle(result, target.close().await)
}

async fn runner_for_execution_path(
    store: Arc<store::SqlStore>,
    repository_path: &str,
) -> Result<Arc<dyn FlowNodeRunner>, Failure> {
    match git_engine::repository_metadata(repository_path) {
        Ok(_) => live_runner(store, repository_path).await,
        Err(Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotFound { .. }) => {
            Ok(Arc::new(UnavailableRunner { repository_missing: true }))
        }
        Err(error) => Err(error.into()),
    }
}

async fn run_execution(
    command: FlowRunCommand,
    store: Arc<store::SqlStore>,
) -> Result<Output, Failure> {
    match command {
        FlowRunCommand::List { flow_id } => {
            let executions =
                workspace_runtime::flow_service::list_flow_executions(&store, flow_id).await?;
            let text = executions
                .iter()
                .map(|execution| {
                    format!("{}\t{:?}\tr{}\n", execution.id, execution.state, execution.revision)
                })
                .collect::<String>();
            Output::new(FLOW_RUN_LIST, &executions, text)
        }
        FlowRunCommand::ForRun { run_id } => {
            let execution =
                workspace_runtime::flow_service::get_flow_execution_for_run(&store, run_id).await?;
            match execution {
                Some(execution) => execution_output(FLOW_RUN_FOR_RUN, &execution),
                None => {
                    Output::new(FLOW_RUN_FOR_RUN, &Option::<FlowExecution>::None, String::new())
                }
            }
        }
        FlowRunCommand::Start { id, version, package } => {
            let package = parse_package(&package)?;
            validate_agent_run_repository_path(&package.repository_path)?;
            let runner =
                runner_for_execution_path(Arc::clone(&store), &package.repository_path).await?;
            let execution = FlowService::new(store, runner).start(id, version, package).await?;
            execution_output(FLOW_RUN_START, &execution)
        }
        FlowRunCommand::Status { id } => {
            let service =
                FlowService::new(store, Arc::new(UnavailableRunner { repository_missing: false }));
            let execution = service.get(id).await?;
            execution_output(FLOW_RUN_STATUS, &execution)
        }
        FlowRunCommand::Approve { id, revision } => {
            let execution = store.get_flow_execution(id.clone()).await?;
            let runner =
                runner_for_execution_path(Arc::clone(&store), &execution.package.repository_path)
                    .await?;
            let service = FlowService::new(store, runner);
            let execution = service.approve(id, revision).await?;
            execution_output(FLOW_RUN_APPROVE, &execution)
        }
        FlowRunCommand::Reject { id, revision } => {
            let execution = store.get_flow_execution(id.clone()).await?;
            let runner =
                runner_for_execution_path(Arc::clone(&store), &execution.package.repository_path)
                    .await?;
            let service = FlowService::new(store, runner);
            let execution = service.reject(id, revision).await?;
            execution_output(FLOW_RUN_REJECT, &execution)
        }
        FlowRunCommand::Resume { id, revision } => {
            let execution = store.get_flow_execution(id.clone()).await?;
            let runner =
                runner_for_execution_path(Arc::clone(&store), &execution.package.repository_path)
                    .await?;
            let service = FlowService::new(store, runner);
            let execution = service.resume(id, revision).await?;
            execution_output(FLOW_RUN_RESUME, &execution)
        }
        FlowRunCommand::Stop { id, revision } => {
            let execution = store.get_flow_execution(id.clone()).await?;
            let runner =
                runner_for_execution_path(Arc::clone(&store), &execution.package.repository_path)
                    .await?;
            let service = FlowService::new(store, runner);
            let execution = service.stop(id, revision).await?;
            execution_output(FLOW_RUN_STOP, &execution)
        }
    }
}

async fn run_remote_execution(
    command: FlowRunCommand,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let target = Target::open(global).await?;
    let result = async {
        let (operation, name) = match command {
            FlowRunCommand::List { flow_id } => {
                let executions = remote_list_executions(&target, flow_id).await?;
                let text = executions
                    .iter()
                    .map(|execution| {
                        format!(
                            "{}\t{:?}\tr{}\n",
                            execution.id, execution.state, execution.revision
                        )
                    })
                    .collect::<String>();
                return Output::new(FLOW_RUN_LIST, &executions, text);
            }
            FlowRunCommand::ForRun { run_id } => {
                (FlowOperation::ForRun { run_id }, FLOW_RUN_FOR_RUN)
            }
            FlowRunCommand::Start { id, version, package } => {
                let definition = remote_saved_definition(&id, version).await?;
                (
                    FlowOperation::Start {
                        flow_id: id,
                        version,
                        package: parse_package(&package)?,
                        definition: Some(definition),
                    },
                    FLOW_RUN_START,
                )
            }
            FlowRunCommand::Status { id } => (FlowOperation::Get { id }, FLOW_RUN_STATUS),
            FlowRunCommand::Approve { id, revision } => {
                (FlowOperation::Approve { id, expected_revision: revision }, FLOW_RUN_APPROVE)
            }
            FlowRunCommand::Reject { id, revision } => {
                (FlowOperation::Reject { id, expected_revision: revision }, FLOW_RUN_REJECT)
            }
            FlowRunCommand::Resume { id, revision } => {
                (FlowOperation::Resume { id, expected_revision: revision }, FLOW_RUN_RESUME)
            }
            FlowRunCommand::Stop { id, revision } => {
                (FlowOperation::Stop { id, expected_revision: revision }, FLOW_RUN_STOP)
            }
        };
        let driving = matches!(
            &operation,
            FlowOperation::Start { .. }
                | FlowOperation::Approve { .. }
                | FlowOperation::Reject { .. }
                | FlowOperation::Resume { .. }
        );
        let response = target.flow(operation).await?;
        match response {
            FlowResult::Execution(execution) => {
                let execution = if driving {
                    wait_for_remote_flow(&target, execution).await?
                } else {
                    execution
                };
                execution_output(name, &execution)
            }
            FlowResult::List { .. } => Err(crate::reply::result_mismatch(FLOW_RUN_LIST)),
            FlowResult::ForRun(Some(execution)) => execution_output(name, &execution),
            FlowResult::ForRun(None) => {
                Output::new(name, &Option::<FlowExecution>::None, String::new())
            }
        }
    }
    .await;
    Failure::settle(result, target.close().await)
}

async fn wait_for_remote_flow(
    target: &Target,
    mut execution: FlowExecution,
) -> Result<FlowExecution, Failure> {
    while execution.state == FlowExecutionState::Running {
        tokio::time::sleep(REMOTE_FLOW_POLL_INTERVAL).await;
        let response = target.flow(FlowOperation::Get { id: execution.id.clone() }).await?;
        let FlowResult::Execution(current) = response else {
            return Err(crate::reply::result_mismatch(FLOW_RUN_STATUS));
        };
        execution = current;
    }
    Ok(execution)
}

async fn remote_list_executions(
    target: &Target,
    flow_id: String,
) -> Result<Vec<FlowExecution>, Failure> {
    let mut offset = 0;
    let mut executions = Vec::new();
    loop {
        let response =
            target.flow(FlowOperation::List { flow_id: flow_id.clone(), offset }).await?;
        let FlowResult::List { executions: page, next_offset } = response else {
            return Err(crate::reply::result_mismatch(FLOW_RUN_LIST));
        };
        executions.extend(page);
        let Some(next) = next_offset else {
            return Ok(executions);
        };
        offset = next;
    }
}

async fn remote_saved_definition(id: &str, version: u32) -> Result<Box<FlowDefinition>, Error> {
    let store = connection()?;
    if id == flows::BUILTIN_FLOW_ID {
        flows::ensure_builtin(&store).await?;
    }
    let record = store.get_flow(id.to_owned()).await?;
    if record.summary.archived {
        return Err(flow_error(FlowRejection::Checkpoint));
    }
    let selected = record
        .versions
        .into_iter()
        .find(|entry| entry.number == version)
        .ok_or_else(|| flow_error(FlowRejection::VersionNotFound))?;
    Ok(Box::new(selected.definition))
}

async fn run_remote(command: FlowCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let execution = match command {
        FlowCommand::Run { command } => command,
        FlowCommand::Start { id, version, package } => {
            FlowRunCommand::Start { id, version, package }
        }
        FlowCommand::Status { id } => FlowRunCommand::Status { id },
        FlowCommand::Approve { id, revision } => FlowRunCommand::Approve { id, revision },
        FlowCommand::Reject { id, revision } => FlowRunCommand::Reject { id, revision },
        FlowCommand::Stop { id, revision } => FlowRunCommand::Stop { id, revision },
        _ => return Err(Error::Validation { reason: REMOTE_FLOW_COMMAND.to_owned() }.into()),
    };
    run_remote_execution(execution, global).await
}

pub async fn run(command: FlowCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() || global.grant.is_some() {
        if global.remote.is_none()
            || global.grant.is_none()
            || global.repo.is_some()
            || global.daemon.is_some()
        {
            return Err(Error::Validation { reason: REMOTE_FLOW_ARGUMENTS.to_owned() }.into());
        }
        return run_remote(command, global).await;
    }
    if global.daemon.is_some() {
        return Err(Error::Validation { reason: REMOTE_FLOW_ARGUMENTS.to_owned() }.into());
    }
    let command = match command {
        FlowCommand::Validate { path } => {
            let yaml = read_yaml(&path)?;
            let definition = flows::import_yaml(&yaml)?;
            return Output::new(
                FLOW_VALIDATE,
                &definition,
                format!("Valid flow: {}\n", definition.name),
            );
        }
        FlowCommand::Parse { path } => {
            let definition = flows::import_yaml(&read_yaml(&path)?)?;
            let json = serde_json::to_string_pretty(&definition)
                .map_err(|error| Error::Ipc { detail: error.to_string() })?;
            return Output::new(FLOW_PARSE, &definition, format!("{json}\n"));
        }
        FlowCommand::Render { path } => {
            let definition = flows::parse_draft_yaml(&read_yaml(&path)?)?;
            let yaml = flows::render_draft_yaml(&definition)?;
            return Output::new(FLOW_RENDER, &yaml, yaml.clone());
        }
        other => other,
    };
    let sql = Arc::new(connection()?);
    flows::ensure_builtin(&sql).await?;
    match command {
        FlowCommand::List => {
            let rows = sql.list_flows().await?;
            let text = rows
                .iter()
                .map(|row| {
                    format!(
                        "{}\t{}\tv{}\n",
                        crate::output::terminal_safe_field(&row.id),
                        crate::output::terminal_safe_field(&row.name),
                        row.latest_version
                    )
                })
                .collect::<String>();
            Output::new(FLOW_LIST, &rows, text)
        }
        FlowCommand::Show { id } => {
            let record = sql.get_flow(id).await?;
            let text = flows::render_draft_yaml(&record.draft)?;
            Output::new(FLOW_SHOW, &record, text)
        }
        FlowCommand::Create { path } => {
            let definition = flows::import_yaml(&read_yaml(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_CREATE, &record, format!("Created {}\n", record.summary.id))
        }
        FlowCommand::Duplicate { id, new_id, name } => {
            let source = sql.get_flow(id).await?;
            let mut definition = source.draft;
            definition.id = new_id;
            definition.name = name;
            flows::validate(&definition)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_DUPLICATE, &record, format!("Duplicated {}\n", record.summary.id))
        }
        FlowCommand::Archive { id } => {
            let summary = sql.set_flow_archived(id, true).await?;
            Output::new(FLOW_ARCHIVE, &summary, format!("Archived {}\n", summary.id))
        }
        FlowCommand::Restore { id } => {
            let summary = sql.set_flow_archived(id, false).await?;
            Output::new(FLOW_RESTORE, &summary, format!("Restored {}\n", summary.id))
        }
        FlowCommand::SaveDraft { path } => {
            let definition = flows::parse_draft_yaml(&read_yaml(&path)?)?;
            let record = sql.save_flow_draft(definition).await?;
            Output::new(FLOW_SAVE_DRAFT, &record, format!("Saved draft {}\n", record.summary.id))
        }
        FlowCommand::SaveVersion { id } => {
            let version = sql.save_flow_version(id, flows::validate).await?;
            Output::new(FLOW_SAVE_VERSION, &version, format!("Saved version {}\n", version.number))
        }
        FlowCommand::Validate { .. } | FlowCommand::Parse { .. } | FlowCommand::Render { .. } => {
            Err(flow_error(FlowRejection::Yaml).into())
        }
        FlowCommand::Simulate { id, choices } => {
            let record = sql.get_flow(id.clone()).await?;
            let simulation = flows::simulate(&record.draft, parse_choices(&choices)?)?;
            sql.record_flow_simulation(id, simulation.clone()).await?;
            let text = simulation
                .events
                .iter()
                .map(|event| match event.outcome.as_deref() {
                    Some(outcome) => format!("{}\t{}\n", event.node_id, outcome),
                    None => format!("{}\t\n", event.node_id),
                })
                .collect::<String>();
            Output::new(FLOW_SIMULATE, &simulation, text)
        }
        FlowCommand::Import { path } => {
            let definition: FlowDefinition = flows::import_yaml(&read_yaml(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_IMPORT, &record, format!("Imported {}\n", record.summary.id))
        }
        FlowCommand::Export { id, version } => {
            let record = sql.get_flow(id).await?;
            let definition = match version {
                Some(number) => {
                    &record
                        .versions
                        .iter()
                        .find(|entry| entry.number == number)
                        .ok_or_else(|| flow_error(FlowRejection::VersionNotFound))?
                        .definition
                }
                None => &record.draft,
            };
            let yaml = flows::export_yaml(definition)?;
            Output::new(FLOW_EXPORT, &yaml, yaml.clone())
        }
        FlowCommand::Run { command } => run_execution(command, sql).await,
        FlowCommand::Start { id, version, package } => {
            run_execution(FlowRunCommand::Start { id, version, package }, sql).await
        }
        FlowCommand::Status { id } => run_execution(FlowRunCommand::Status { id }, sql).await,
        FlowCommand::Approve { id, revision } => {
            run_execution(FlowRunCommand::Approve { id, revision }, sql).await
        }
        FlowCommand::Reject { id, revision } => {
            run_execution(FlowRunCommand::Reject { id, revision }, sql).await
        }
        FlowCommand::Stop { id, revision } => {
            run_execution(FlowRunCommand::Stop { id, revision }, sql).await
        }
    }
}
