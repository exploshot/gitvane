use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use clap::Subcommand;
use serde::Serialize;
use shared_errors::{Error, FlowRejection, MicroVmRefusal};
use shared_types::AgentCli;
use shared_types::agent_runtime::{IsolationClass, validate_agent_run_repository_path};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowExecutionState, FlowLimits, FlowNode,
    FlowNodeSettings, FlowNodeState, FlowNodeType, FlowPackage, FlowPosition, FlowRecord,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::flow_edit;
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_library;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flows;

use crate::GlobalArgs;
use crate::commands::review_local;
use crate::reply::{Failure, Output, expect_variant};
use crate::target::Target;

const FLOW_YAML_PATH_HELP: &str = "Flow YAML regular file path; stdin and pipes are refused";
const FLOW_LIST: &str = "flow.list";
const FLOW_SHOW: &str = "flow.show";
const FLOW_VALIDATE: &str = "flow.validate";
const FLOW_SIMULATE: &str = "flow.simulate";
const FLOW_PREFLIGHT: &str = "flow.preflight";
const PREFLIGHT_READY: &str = "ready";
const PREFLIGHT_DRAFT: &str = "\tdraft";
const PREFLIGHT_BLOCKED: &str = "blocked";
const FLOW_IMPORT: &str = "flow.import";
const FLOW_EXPORT: &str = "flow.export";
const FLOW_CREATE: &str = "flow.create";
const FLOW_DUPLICATE: &str = "flow.duplicate";
const FLOW_ARCHIVE: &str = "flow.archive";
const FLOW_RESTORE: &str = "flow.restore";
const FLOW_SAVE_DRAFT: &str = "flow.save-draft";
const FLOW_SAVE_VERSION: &str = "flow.save-version";
const FLOW_EDIT: &str = "flow.edit";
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
        #[arg(help = FLOW_YAML_PATH_HELP)]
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
        #[arg(help = FLOW_YAML_PATH_HELP)]
        path: PathBuf,
    },
    #[command(about = "Save a version of a flow")]
    SaveVersion {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Edit a saved flow draft")]
    Edit {
        #[arg(help = "Flow identifier")]
        id: String,
        #[command(subcommand)]
        command: FlowEditCommand,
    },
    #[command(about = "Parse flow YAML")]
    Parse {
        #[arg(help = FLOW_YAML_PATH_HELP)]
        path: PathBuf,
    },
    #[command(about = "Render flow YAML")]
    Render {
        #[arg(help = FLOW_YAML_PATH_HELP)]
        path: PathBuf,
    },
    #[command(about = "Validate flow YAML")]
    Validate {
        #[arg(help = FLOW_YAML_PATH_HELP)]
        path: PathBuf,
    },
    #[command(about = "Simulate a saved flow")]
    Simulate {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long = "choice", help = "Node outcome as NODE=OUTCOME")]
        choices: Vec<String>,
    },
    #[command(about = "Check whether this repository can isolate the agents of a saved flow")]
    Preflight {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long, help = "Saved version to check instead of the draft")]
        version: Option<u32>,
    },
    #[command(about = "Import flow YAML")]
    Import {
        #[arg(help = FLOW_YAML_PATH_HELP)]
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
pub enum FlowEditCommand {
    #[command(about = "Add a node to the draft")]
    AddNode {
        #[arg(help = "Node type, for example agents.run")]
        kind: String,
        #[arg(help = "Node label")]
        label: String,
        #[arg(help = "Canvas x position")]
        x: i32,
        #[arg(help = "Canvas y position")]
        y: i32,
    },
    #[command(about = "Remove a node and its edges")]
    RemoveNode {
        #[arg(help = "Node identifier")]
        node: String,
    },
    #[command(about = "Move a node")]
    MoveNode {
        #[arg(help = "Node identifier")]
        node: String,
        #[arg(help = "Canvas x position")]
        x: i32,
        #[arg(help = "Canvas y position")]
        y: i32,
    },
    #[command(about = "Arrange all nodes in columns from the trigger")]
    AutoLayout,
    #[command(about = "Connect a node outcome to a node")]
    Connect {
        #[arg(help = "Source node identifier")]
        from: String,
        #[arg(help = "Source outcome")]
        outcome: String,
        #[arg(help = "Target node identifier")]
        to: String,
    },
    #[command(about = "Disconnect a node outcome")]
    Disconnect {
        #[arg(help = "Source node identifier")]
        from: String,
        #[arg(help = "Source outcome")]
        outcome: String,
    },
    #[command(about = "Rename a node")]
    Label {
        #[arg(help = "Node identifier")]
        node: String,
        #[arg(help = "Node label")]
        label: String,
    },
    #[command(about = "Replace node settings")]
    Settings {
        #[arg(help = "Node identifier")]
        node: String,
        #[arg(long, help = "Agent role")]
        role: Option<String>,
        #[arg(long, help = "Agent: auto, codex, claude, antigravity or a gpt- or claude- model")]
        provider: Option<String>,
        #[arg(long, help = "Parallel agents")]
        concurrency: Option<u32>,
        #[arg(long, help = "Agent workspace")]
        workspace: Option<String>,
        #[arg(long, help = "Retry attempts")]
        max_attempts: Option<u32>,
    },
    #[command(about = "Set flow limits")]
    Limits {
        #[arg(help = "Maximum parallel agents")]
        max_parallel_agents: u32,
        #[arg(help = "Maximum execution steps")]
        max_steps: u32,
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

fn parse_node_type(kind: String) -> Result<FlowNodeType, Error> {
    serde_json::from_value(serde_json::Value::String(kind))
        .map_err(|_| flow_error(FlowRejection::NodeShape))
}

fn apply_edit(definition: &mut FlowDefinition, command: FlowEditCommand) -> Result<(), Error> {
    match command {
        FlowEditCommand::AddNode { kind, label, x, y } => {
            flow_edit::add_node(definition, parse_node_type(kind)?, &label, FlowPosition { x, y })
                .map(drop)
        }
        FlowEditCommand::RemoveNode { node } => flow_edit::remove_node(definition, &node),
        FlowEditCommand::MoveNode { node, x, y } => {
            flow_edit::move_node(definition, &node, FlowPosition { x, y })
        }
        FlowEditCommand::AutoLayout => flow_edit::auto_layout(definition),
        FlowEditCommand::Connect { from, outcome, to } => {
            flow_edit::connect(definition, FlowEdge { from, outcome, to })
        }
        FlowEditCommand::Disconnect { from, outcome } => {
            flow_edit::disconnect(definition, &from, &outcome)
        }
        FlowEditCommand::Label { node, label } => flow_edit::set_label(definition, &node, &label),
        FlowEditCommand::Settings {
            node,
            role,
            provider,
            concurrency,
            workspace,
            max_attempts,
        } => flow_edit::set_settings(
            definition,
            &node,
            FlowNodeSettings { role, provider, concurrency, workspace, max_attempts },
        ),
        FlowEditCommand::Limits { max_parallel_agents, max_steps } => {
            flow_edit::set_limits(definition, FlowLimits { max_parallel_agents, max_steps })
        }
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreflightReport {
    ready: bool,
    version: Option<u32>,
    backend: Option<IsolationClass>,
    refusal: Option<MicroVmRefusal>,
    sandbox_opt_in: bool,
}

async fn preflight(
    store: Arc<store::SqlStore>,
    definition: FlowDefinition,
    version: Option<u32>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let target = Target::open(global).await?;
    let result = async {
        let local = target.local()?;
        let runs = review_local::services(local, store, None)?;
        let repository = PathBuf::from(target.repository_path()?);
        let checked = run_blocking(FLOW_PREFLIGHT, move || {
            runs.flow_isolation_preflight(&repository, &definition)
        })
        .await?;
        let report = PreflightReport {
            ready: checked.ready(),
            version,
            backend: checked.backend,
            refusal: checked.refusal,
            sandbox_opt_in: checked.sandbox_opt_in,
        };
        let mut text = if report.ready { PREFLIGHT_READY } else { PREFLIGHT_BLOCKED }.to_owned();
        match version {
            Some(number) => text.push_str(&format!("\tversion {number}")),
            None => text.push_str(PREFLIGHT_DRAFT),
        }
        if let Some(backend) = report.backend {
            text.push_str(&format!("\t{backend}"));
        }
        if let Some(refusal) = report.refusal {
            text.push_str(&format!("\t{refusal}"));
        }
        text.push('\n');
        Output::new(FLOW_PREFLIGHT, &report, text)
    }
    .await;
    Failure::settle(result, target.close().await)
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
        let guest = gitvane_core::flow_start::installed_check_guest()
            .map_err(|_| flow_error(FlowRejection::ExecutionUnavailable))?;
        Ok(gitvane_core::flow_start::live_flow_runner(runs, store, guest, local.scope()))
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
        Err(error) if error.is_repository_unavailable() => {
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
            let execution =
                gitvane_core::flow_start::start_flow(store, runner, id, version, package).await?;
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
                let definition = saved_definition(&id, version).await?;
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
            FlowOperation::Approve { .. }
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
        expect_variant!(response, FlowResult::Execution(current), FLOW_RUN_STATUS);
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
        expect_variant!(
            response,
            FlowResult::List { executions: page, next_offset },
            FLOW_RUN_LIST
        );
        executions.extend(page);
        let Some(next) = next_offset else {
            return Ok(executions);
        };
        offset = next;
    }
}

fn record_definition(record: FlowRecord, version: Option<u32>) -> Result<FlowDefinition, Error> {
    let Some(number) = version else { return Ok(record.draft) };
    record
        .versions
        .into_iter()
        .find(|entry| entry.number == number)
        .map(|entry| entry.definition)
        .ok_or_else(|| flow_error(FlowRejection::VersionNotFound))
}

async fn saved_execution(id: &str, global: &GlobalArgs) -> Result<FlowExecution, Failure> {
    if global.remote.is_none() {
        return Ok(connection()?.get_flow_execution(id.to_owned()).await?);
    }
    let target = Target::open(global).await?;
    let result = async {
        let response = target.flow(FlowOperation::Get { id: id.to_owned() }).await?;
        expect_variant!(response, FlowResult::Execution(execution), FLOW_RUN_STATUS);
        Ok(execution)
    }
    .await;
    Failure::settle(result, target.close().await)
}

pub(crate) async fn starts_antigravity(
    command: &FlowCommand,
    global: &GlobalArgs,
) -> Result<bool, Failure> {
    let definition = match command {
        FlowCommand::Start { id, version, .. }
        | FlowCommand::Run { command: FlowRunCommand::Start { id, version, .. } } => {
            *saved_definition(id, *version).await?
        }
        FlowCommand::Run { command: FlowRunCommand::Resume { id, .. } } => {
            saved_execution(id, global).await?.definition
        }
        _ => return Ok(false),
    };
    for provider in definition.nodes.iter().filter_map(|node| node.settings.provider.as_deref()) {
        if flows::FlowAgent::parse(provider)?.cli() == Some(AgentCli::Antigravity) {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn saved_definition(id: &str, version: u32) -> Result<Box<FlowDefinition>, Error> {
    let store = connection()?;
    if id == flows::BUILTIN_FLOW_ID {
        flows::ensure_builtin(&store).await?;
    }
    let record = store.get_flow(id.to_owned()).await?;
    if record.summary.archived {
        return Err(flow_error(FlowRejection::Checkpoint));
    }
    record_definition(record, Some(version)).map(Box::new)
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
            let yaml = flow_library::read_flow_file(&path)?;
            let definition = flows::import_yaml(&yaml)?;
            return Output::new(
                FLOW_VALIDATE,
                &definition,
                format!("Valid flow: {}\n", definition.name),
            );
        }
        FlowCommand::Parse { path } => {
            let definition = flows::import_yaml(&flow_library::read_flow_file(&path)?)?;
            let json = serde_json::to_string_pretty(&definition)
                .map_err(|error| Error::Ipc { detail: error.to_string() })?;
            return Output::new(FLOW_PARSE, &definition, format!("{json}\n"));
        }
        FlowCommand::Render { path } => {
            let definition = flows::parse_draft_yaml(&flow_library::read_flow_file(&path)?)?;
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
            let definition = flows::import_yaml(&flow_library::read_flow_file(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_CREATE, &record, format!("Created {}\n", record.summary.id))
        }
        FlowCommand::Duplicate { id, new_id, name } => {
            let record = flow_library::duplicate(&sql, id, new_id, name).await?;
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
            let definition = flows::parse_draft_yaml(&flow_library::read_flow_file(&path)?)?;
            let record = flow_library::save_draft(&sql, definition).await?;
            Output::new(FLOW_SAVE_DRAFT, &record, format!("Saved draft {}\n", record.summary.id))
        }
        FlowCommand::SaveVersion { id } => {
            let version = flow_library::save_version(&sql, id).await?;
            Output::new(FLOW_SAVE_VERSION, &version, format!("Saved version {}\n", version.number))
        }
        FlowCommand::Edit { id, command } => {
            let mut definition = sql.get_flow(id).await?.draft;
            apply_edit(&mut definition, command)?;
            let record = flow_library::save_draft(&sql, definition).await?;
            Output::new(FLOW_EDIT, &record, format!("Saved draft {}\n", record.summary.id))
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
        FlowCommand::Preflight { id, version } => {
            let definition = record_definition(sql.get_flow(id).await?, version)?;
            preflight(sql, definition, version, global).await
        }
        FlowCommand::Import { path } => {
            let definition: FlowDefinition =
                flows::import_yaml(&flow_library::read_flow_file(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_IMPORT, &record, format!("Imported {}\n", record.summary.id))
        }
        FlowCommand::Export { id, version } => {
            let definition = record_definition(sql.get_flow(id).await?, version)?;
            let yaml = flows::export_yaml(&definition)?;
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
