use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Subcommand};
use serde::Serialize;
use shared_errors::{Error, FlowRejection, MicroVmRefusal};
use shared_types::agent_runtime::{IsolationClass, validate_agent_run_repository_path};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowExecutionState, FlowLimits, FlowNode,
    FlowNodeSettings, FlowNodeState, FlowNodeType, FlowPackage, FlowPosition, FlowRecord,
};
use shared_types::release_flow::{ReleaseAction, ReleasePreview};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::flow_edit;
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress, resumable};
use workspace_runtime::flow_library;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flow_spending::FlowSpending;
use workspace_runtime::flows;
use workspace_runtime::release_execution::ReleaseFlowRunner;
use workspace_runtime::release_local::LocalReleaseHost;
use workspace_runtime::release_service::{ReleaseStart, command_digest, pull_request_offer};

use crate::GlobalArgs;
use crate::commands::review_local;
use crate::copy;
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
const FLOW_RUN_RELEASE: &str = "flow.run.release";
const PACKAGE_INVALID: &str = "flow execution package is invalid";
const PACKAGE_TOO_LARGE: &str = "flow execution package exceeds the size limit";
const MAX_PACKAGE_JSON_BYTES: usize = 8 * 1024 * 1024;
const REMOTE_FLOW_POLL_INTERVAL: Duration = Duration::from_millis(200);
const REMOTE_FLOW_ARGUMENTS: &str =
    "remote flows require --remote and --grant without --repo or --daemon";
const REMOTE_FLOW_COMMAND: &str = "flow command is unavailable for remote repositories";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FlowFileArgs {
    #[arg(help = FLOW_YAML_PATH_HELP)]
    pub(crate) path: PathBuf,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FlowIdArgs {
    #[arg(help = "Flow identifier")]
    id: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FlowExecutionArgs {
    #[arg(help = "Flow execution identifier")]
    id: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FlowRevisionArgs {
    #[arg(help = "Flow execution identifier")]
    pub(crate) id: String,
    #[arg(long, help = "Expected execution revision")]
    revision: u64,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FlowStartArgs {
    #[arg(help = "Flow identifier")]
    pub(crate) id: String,
    #[arg(long, help = "Saved flow version")]
    pub(crate) version: u32,
    #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "Execution package JSON")]
    package: String,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FlowReleaseArgs {
    #[arg(long, help = "Show what every step would do and change nothing")]
    pub(crate) preview: bool,
    #[arg(long, value_name = "DIGEST", conflicts_with = "preview", help = "Run the approved list")]
    approve: Option<String>,
    #[arg(
        long = "allow-command",
        value_name = "DIGEST",
        requires = "approve",
        help = "Approve one command by the digest of its text"
    )]
    allow_commands: Vec<String>,
    #[arg(long, value_name = "ID", help = "Release execution to continue or close")]
    execution: Option<String>,
    #[arg(long, requires = "execution", conflicts_with_all = ["preview", "approve"], help = "Close the release execution")]
    close: bool,
    #[arg(long, requires = "close", help = "Undo the promotions and the tag that were not pushed")]
    put_back: bool,
    #[arg(long, default_value = flows::RELEASE_FLOW_ID, help = "Flow identifier")]
    flow: String,
    #[arg(long, help = "Saved flow version")]
    version: Option<u32>,
    #[arg(long, value_parser = crate::parse_text, help = "Tag to create")]
    tag: Option<String>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FlowCommand {
    #[command(about = "List saved flows")]
    List,
    #[command(about = "Show a saved flow")]
    Show(FlowIdArgs),
    #[command(about = "Create a flow from YAML")]
    Create(FlowFileArgs),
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
    Archive(FlowIdArgs),
    #[command(about = "Restore an archived flow")]
    Restore(FlowIdArgs),
    #[command(about = "Save a flow draft from YAML")]
    SaveDraft(FlowFileArgs),
    #[command(about = "Save a version of a flow")]
    SaveVersion(FlowIdArgs),
    #[command(about = "Edit a saved flow draft")]
    Edit {
        #[arg(help = "Flow identifier")]
        id: String,
        #[command(subcommand)]
        command: FlowEditCommand,
    },
    #[command(about = "Parse flow YAML")]
    Parse(FlowFileArgs),
    #[command(about = "Render flow YAML")]
    Render(FlowFileArgs),
    #[command(about = "Validate flow YAML")]
    Validate(FlowFileArgs),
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
    Import(FlowFileArgs),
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
    Start(FlowStartArgs),
    #[command(about = "Show flow execution status")]
    Status(FlowExecutionArgs),
    #[command(about = "Approve a flow execution")]
    Approve(FlowRevisionArgs),
    #[command(about = "Reject a flow execution")]
    Reject(FlowRevisionArgs),
    #[command(about = "Stop a flow execution")]
    Stop(FlowRevisionArgs),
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
        #[arg(
            long,
            help = "Agent: auto, codex, claude, antigravity, a gpt- or claude- model, or account:ID for one model account"
        )]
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
    #[command(about = "Run the release flow of a repository")]
    Release(FlowReleaseArgs),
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
    Start(FlowStartArgs),
    #[command(about = "Show flow execution status")]
    Status(FlowExecutionArgs),
    #[command(about = "Approve a flow execution")]
    Approve(FlowRevisionArgs),
    #[command(about = "Reject a flow execution")]
    Reject(FlowRevisionArgs),
    #[command(about = "Resume a flow execution")]
    Resume(FlowRevisionArgs),
    #[command(about = "Stop a flow execution")]
    Stop(FlowRevisionArgs),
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
            self.admit_repository(&execution.package.repository_path)?;
            Err(flow_error(FlowRejection::ExecutionUnavailable))
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.admit_repository(&execution.package.repository_path)?;
            Err(flow_error(FlowRejection::ExecutionUnavailable))
        })
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.admit_repository(&execution.package.repository_path)?;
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
            FlowNodeSettings {
                role,
                provider,
                concurrency,
                workspace,
                max_attempts,
                release: None,
            },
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

pub(super) fn execution_output(
    command: &'static str,
    execution: &FlowExecution,
) -> Result<Output, Failure> {
    let mut text =
        format!("{}\t{}\tr{}", execution.id, texts::words(&execution.state), execution.revision);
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
        if !resumable(execution) {
            text.push('\n');
            text.push_str(&copy::FLOW_FAILED_STEP_NOTE);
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
    spending: FlowSpending,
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
        let path = local.repository_path()?.to_owned();
        let checked =
            run_blocking(FLOW_PREFLIGHT, move || runs.flow_isolation_preflight(&definition, &path))
                .await?;
        let report = PreflightReport {
            ready: checked.ready(),
            version,
            backend: checked.backend,
            refusal: checked.refusal,
            spending: checked.spending,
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
        if report.spending.agents > 0 {
            text.push('\t');
            text.push_str(&copy::flow_spending_limit(
                report.spending.limits(),
                report.spending.agents,
            ));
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
        runs.reconcile().await?;
        let guest = gitvane_core::flow_start::installed_check_guest(runs.as_ref(), repository_path)
            .map_err(|_| flow_error(FlowRejection::ExecutionUnavailable))?;
        Ok(gitvane_core::flow_start::live_flow_runner(runs, store, guest, local.scope()))
    }
    .await;
    Failure::settle(result, target.close().await)
}

pub(super) async fn runner_for_execution_path(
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

async fn service_for_execution(
    store: Arc<store::SqlStore>,
    id: &str,
) -> Result<FlowService, Failure> {
    let execution = store.get_flow_execution(id.to_owned()).await?;
    let path = &execution.package.repository_path;
    let runner: Arc<dyn FlowNodeRunner> = if execution.release.is_some() {
        Arc::new(ReleaseFlowRunner::new(release_host(Arc::clone(&store), path).await?))
    } else {
        runner_for_execution_path(Arc::clone(&store), path).await?
    };
    Ok(FlowService::new(store, runner))
}

fn execution_list_output(executions: Vec<FlowExecution>) -> Result<Output, Failure> {
    let text = executions
        .iter()
        .map(|execution| {
            format!(
                "{}\t{}\tr{}\n",
                execution.id,
                texts::words(&execution.state),
                execution.revision
            )
        })
        .collect::<String>();
    Output::new(FLOW_RUN_LIST, &executions, text)
}

async fn release(
    args: FlowReleaseArgs,
    store: Arc<store::SqlStore>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    flows::ensure_builtin(&store).await?;
    let path = match &args.execution {
        Some(id) => store.get_flow_execution(id.clone()).await?.package.repository_path,
        None => {
            let target = Target::open(global).await?;
            let path = target.local().and_then(|local| local.repository_path().map(str::to_owned));
            Failure::settle(path, target.close().await)?
        }
    };
    let host = release_host(Arc::clone(&store), &path).await?;
    let runner = Arc::new(ReleaseFlowRunner::new(host.clone()));
    let service = FlowService::new(Arc::clone(&store), runner);
    if args.preview {
        return preview_release(&service, host.as_ref(), &store, args).await;
    }
    let execution = match (args.execution, args.approve) {
        (Some(id), approve) => {
            let revision = service.get(id.clone()).await?.revision;
            if args.close {
                service.close_release(id, revision, args.put_back, host.as_ref()).await?
            } else {
                service
                    .resume_release(host.as_ref(), id, revision, approve, args.allow_commands)
                    .await?
            }
        }
        (None, Some(digest)) => {
            let version = release_version(&store, &args.flow, args.version).await?;
            service
                .start_release(
                    host.as_ref(),
                    ReleaseStart {
                        flow_id: args.flow,
                        version,
                        repository_path: path,
                        tag_name: args.tag,
                        digest,
                        commands: args.allow_commands,
                    },
                )
                .await?
        }
        (None, None) => return Err(flow_error(FlowRejection::Checkpoint).into()),
    };
    if let Some(offer) = pull_request_offer(&execution) {
        eprintln!("{}", copy::flow_protected_branch(&offer.source_branch, &offer.target_branch));
    }
    execution_output(FLOW_RUN_RELEASE, &execution)
}

async fn release_host(
    store: Arc<store::SqlStore>,
    path: &str,
) -> Result<Arc<LocalReleaseHost>, Failure> {
    let global = GlobalArgs { repo: Some(PathBuf::from(path)), ..GlobalArgs::default() };
    let target = Target::open(&global).await?;
    let host = async {
        let local = target.local()?;
        let host = LocalReleaseHost::new(
            path.to_owned(),
            local.default_credentials(),
            store,
            gitvane_core::flow_start::installed_worker_backend,
            local.release_jobs()?,
        );
        Ok::<_, Failure>(Arc::new(host))
    }
    .await;
    Failure::settle(host, target.close().await)
}

async fn release_version(
    store: &store::SqlStore,
    flow: &str,
    version: Option<u32>,
) -> Result<u32, Failure> {
    if let Some(version) = version {
        return Ok(version);
    }
    let record = store.get_flow(flow.to_owned()).await?;
    record
        .versions
        .iter()
        .map(|saved| saved.number)
        .max()
        .ok_or_else(|| flow_error(FlowRejection::VersionNotFound).into())
}

async fn preview_release(
    service: &FlowService,
    host: &LocalReleaseHost,
    store: &store::SqlStore,
    args: FlowReleaseArgs,
) -> Result<Output, Failure> {
    let (preview, digest) = match args.execution {
        Some(id) => service.preview_remaining(host, id).await?,
        None => {
            let version = release_version(store, &args.flow, args.version).await?;
            service.preview_release(host, args.flow, version, args.tag).await?
        }
    };
    let mut text = String::new();
    for step in &preview.plan.steps {
        text.push_str(&format!("{}\t{}\n", step.node_id, texts::words(&step.action)));
    }
    for list in &preview.commits {
        for commit in &list.commits {
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                list.node_id, list.ref_name, commit.oid, commit.summary
            ));
        }
    }
    for step in &preview.plan.steps {
        if let ReleaseAction::Command { command, isolation, .. } = &step.action {
            let allow = command_digest(command);
            text.push_str(&format!("{}\t{isolation}\t--allow-command {allow}\n", step.node_id));
            for line in command.lines() {
                text.push_str(&format!("| {line}\n"));
            }
        }
    }
    for notice in &preview.notices {
        text.push_str(&format!(
            "{}	{}
",
            notice.node_id, notice.reason
        ));
    }
    for block in &preview.blocks {
        text.push_str(&format!("{}\t{}\n", block.node_id, block.reason));
    }
    text.push_str(&format!("{digest}\n"));
    Output::new(FLOW_RUN_RELEASE, &ReleasePreviewReport { digest, preview }, text)
}

#[derive(Serialize)]
struct ReleasePreviewReport {
    digest: String,
    preview: ReleasePreview,
}

async fn run_execution(
    command: FlowRunCommand,
    store: Arc<store::SqlStore>,
) -> Result<Output, Failure> {
    match command {
        FlowRunCommand::Release(_) => {
            Err(flow_error(FlowRejection::ReleaseNotAvailableHere).into())
        }
        FlowRunCommand::List { flow_id } => {
            let executions =
                workspace_runtime::flow_service::list_flow_executions(&store, flow_id).await?;
            execution_list_output(executions)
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
        FlowRunCommand::Start(FlowStartArgs { id, version, package }) => {
            let package = parse_package(&package)?;
            validate_agent_run_repository_path(&package.repository_path)?;
            let runner =
                runner_for_execution_path(Arc::clone(&store), &package.repository_path).await?;
            let definition = saved_definition(&id, version).await?;
            let spending =
                FlowSpending::of(&definition, &store.load_configured_account_registry()?)?;
            if spending.agents > 0 {
                eprintln!("{}", copy::flow_spending_limit(spending.limits(), spending.agents));
            }
            let execution = FlowService::new(store, runner).start(id, version, package).await?;
            execution_output(FLOW_RUN_START, &execution)
        }
        FlowRunCommand::Status(FlowExecutionArgs { id }) => {
            let service =
                FlowService::new(store, Arc::new(UnavailableRunner { repository_missing: false }));
            let execution = service.get(id).await?;
            execution_output(FLOW_RUN_STATUS, &execution)
        }
        FlowRunCommand::Approve(FlowRevisionArgs { id, revision }) => {
            let service = service_for_execution(store, &id).await?;
            let execution = service.approve(id, revision).await?;
            execution_output(FLOW_RUN_APPROVE, &execution)
        }
        FlowRunCommand::Reject(FlowRevisionArgs { id, revision }) => {
            let service = service_for_execution(store, &id).await?;
            let execution = service.reject(id, revision).await?;
            execution_output(FLOW_RUN_REJECT, &execution)
        }
        FlowRunCommand::Resume(FlowRevisionArgs { id, revision }) => {
            let service = service_for_execution(store, &id).await?;
            let execution = service.resume(id, revision).await?;
            execution_output(FLOW_RUN_RESUME, &execution)
        }
        FlowRunCommand::Stop(FlowRevisionArgs { id, revision }) => {
            let service = service_for_execution(store, &id).await?;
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
            FlowRunCommand::Release(_) => {
                return Err(flow_error(FlowRejection::ReleaseNotAvailableHere).into());
            }
            FlowRunCommand::List { flow_id } => {
                let executions = remote_list_executions(&target, flow_id).await?;
                return execution_list_output(executions);
            }
            FlowRunCommand::ForRun { run_id } => {
                (FlowOperation::ForRun { run_id }, FLOW_RUN_FOR_RUN)
            }
            FlowRunCommand::Start(FlowStartArgs { id, version, package }) => {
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
            FlowRunCommand::Status(FlowExecutionArgs { id }) => {
                (FlowOperation::Get { id }, FLOW_RUN_STATUS)
            }
            FlowRunCommand::Approve(FlowRevisionArgs { id, revision }) => {
                (FlowOperation::Approve { id, expected_revision: revision }, FLOW_RUN_APPROVE)
            }
            FlowRunCommand::Reject(FlowRevisionArgs { id, revision }) => {
                (FlowOperation::Reject { id, expected_revision: revision }, FLOW_RUN_REJECT)
            }
            FlowRunCommand::Resume(FlowRevisionArgs { id, revision }) => {
                (FlowOperation::Resume { id, expected_revision: revision }, FLOW_RUN_RESUME)
            }
            FlowRunCommand::Stop(FlowRevisionArgs { id, revision }) => {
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

pub(crate) async fn saved_definition(id: &str, version: u32) -> Result<Box<FlowDefinition>, Error> {
    let store = connection()?;
    if id == flows::BUILTIN_FLOW_ID || id == flows::RELEASE_FLOW_ID {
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
        FlowCommand::Start(args) => FlowRunCommand::Start(args),
        FlowCommand::Status(args) => FlowRunCommand::Status(args),
        FlowCommand::Approve(args) => FlowRunCommand::Approve(args),
        FlowCommand::Reject(args) => FlowRunCommand::Reject(args),
        FlowCommand::Stop(args) => FlowRunCommand::Stop(args),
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
        FlowCommand::Validate(FlowFileArgs { path }) => {
            let yaml = flow_library::read_flow_file(&path)?;
            let definition = flows::import_yaml(&yaml)?;
            return Output::new(
                FLOW_VALIDATE,
                &definition,
                format!("{}\n", copy::flow_valid(&definition.name)),
            );
        }
        FlowCommand::Parse(FlowFileArgs { path }) => {
            let definition = flows::import_yaml(&flow_library::read_flow_file(&path)?)?;
            let json = serde_json::to_string_pretty(&definition)
                .map_err(|error| Error::Ipc { detail: error.to_string() })?;
            return Output::new(FLOW_PARSE, &definition, format!("{json}\n"));
        }
        FlowCommand::Render(FlowFileArgs { path }) => {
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
        FlowCommand::Show(FlowIdArgs { id }) => {
            let record = sql.get_flow(id).await?;
            let text = flows::render_draft_yaml(&record.draft)?;
            Output::new(FLOW_SHOW, &record, text)
        }
        FlowCommand::Create(FlowFileArgs { path }) => {
            let definition = flows::import_yaml(&flow_library::read_flow_file(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(
                FLOW_CREATE,
                &record,
                format!("{}\n", copy::flow_created(&record.summary.id)),
            )
        }
        FlowCommand::Duplicate { id, new_id, name } => {
            let record = flow_library::duplicate(&sql, id, new_id, name).await?;
            Output::new(
                FLOW_DUPLICATE,
                &record,
                format!("{}\n", copy::flow_duplicated(&record.summary.id)),
            )
        }
        FlowCommand::Archive(FlowIdArgs { id }) => {
            let summary = sql.set_flow_archived(id, true).await?;
            Output::new(FLOW_ARCHIVE, &summary, format!("{}\n", copy::flow_archived(&summary.id)))
        }
        FlowCommand::Restore(FlowIdArgs { id }) => {
            let summary = sql.set_flow_archived(id, false).await?;
            Output::new(FLOW_RESTORE, &summary, format!("{}\n", copy::flow_restored(&summary.id)))
        }
        FlowCommand::SaveDraft(FlowFileArgs { path }) => {
            let definition = flows::parse_draft_yaml(&flow_library::read_flow_file(&path)?)?;
            let record = flow_library::save_draft(&sql, definition).await?;
            Output::new(
                FLOW_SAVE_DRAFT,
                &record,
                format!("{}\n", copy::flow_saved_draft(&record.summary.id)),
            )
        }
        FlowCommand::SaveVersion(FlowIdArgs { id }) => {
            let version = flow_library::save_version(&sql, id).await?;
            Output::new(
                FLOW_SAVE_VERSION,
                &version,
                format!("{}\n", copy::flow_saved_version(version.number)),
            )
        }
        FlowCommand::Edit { id, command } => {
            let mut definition = sql.get_flow(id).await?.draft;
            apply_edit(&mut definition, command)?;
            let record = flow_library::save_draft(&sql, definition).await?;
            Output::new(
                FLOW_EDIT,
                &record,
                format!("{}\n", copy::flow_saved_draft(&record.summary.id)),
            )
        }
        FlowCommand::Validate(FlowFileArgs { .. })
        | FlowCommand::Parse(FlowFileArgs { .. })
        | FlowCommand::Render(FlowFileArgs { .. }) => Err(flow_error(FlowRejection::Yaml).into()),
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
        FlowCommand::Import(FlowFileArgs { path }) => {
            let definition: FlowDefinition =
                flows::import_yaml(&flow_library::read_flow_file(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(
                FLOW_IMPORT,
                &record,
                format!("{}\n", copy::flow_imported(&record.summary.id)),
            )
        }
        FlowCommand::Export { id, version } => {
            let definition = record_definition(sql.get_flow(id).await?, version)?;
            let yaml = flows::export_yaml(&definition)?;
            Output::new(FLOW_EXPORT, &yaml, yaml.clone())
        }
        FlowCommand::Run { command: FlowRunCommand::Release(args) } => {
            release(args, sql, global).await
        }
        FlowCommand::Run { command } => run_execution(command, sql).await,
        FlowCommand::Start(args) => run_execution(FlowRunCommand::Start(args), sql).await,
        FlowCommand::Status(args) => run_execution(FlowRunCommand::Status(args), sql).await,
        FlowCommand::Approve(args) => run_execution(FlowRunCommand::Approve(args), sql).await,
        FlowCommand::Reject(args) => run_execution(FlowRunCommand::Reject(args), sql).await,
        FlowCommand::Stop(args) => run_execution(FlowRunCommand::Stop(args), sql).await,
    }
}
