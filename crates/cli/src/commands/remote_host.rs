use crate::data_dir;
use crate::reply::{Failure, Output};
use clap::{Args, Subcommand};
use gitvane_core::remote_connections::{self, SshConfigListingFailure, SshProbeFailure};
use gitvane_core::remote_connections::{HeadlessRemoteConnection, RemoteWorkerFailure};
use gitvane_core::remote_consent::{ConsentPreviewFailure, DeploymentConsentService};
use gitvane_core::remote_workers::{
    OutputOwner, RemoteWorkerLaunch, RemoteWorkerOutcome, RemoteWorkerOutputEvent,
    RemoteWorkerOutputUpdate, project,
};
use providers_remote::{SshConnectConfig, TransportLimits};
use serde::Serialize;
use shared_errors::{Error, ErrorClass, SshDirectoryError, SshHostSpecsError};
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_connect::{RemoteDirectoryRequest, SshConfigHosts};
use shared_types::remote_consent::{RemoteDeploymentConsentRequest, RemoteDeploymentTarget};
use shared_types::remote_host_specs::RemoteHostSpecsRequest;
use shared_types::remote_protocol::ProtocolText;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const HOSTS_COMMAND: &str = "remote-host.hosts";
const DIRECTORY_COMMAND: &str = "remote-host.directory";
const SPECS_COMMAND: &str = "remote-host.specs";
const CONNECT_COMMAND: &str = "remote-host.connect";
const WORKER_PROFILES_COMMAND: &str = "remote-host.worker-profiles";
const LAUNCH_COMMAND: &str = "remote-host.launch";
const OUTPUT_COMMAND: &str = "remote-host.output";
const CONSENT_PREPARE_COMMAND: &str = "remote-host.consent.prepare";
const CONSENT_GRANT_COMMAND: &str = "remote-host.consent.grant";
const CONSENT_REVOKE_COMMAND: &str = "remote-host.consent.revoke";
const CONSENT_LIST_COMMAND: &str = "remote-host.consent.list";
const SSH_CONFIG_CODE: &str = "ssh_config";
const SSH_DIRECTORY_CODE: &str = "ssh_directory";
const SSH_SPECS_CODE: &str = "ssh_host_specs";
const SSH_CONFIG_TASK: &str = "SSH config listing task failed";
const CONSENT_DISCOVERY_CODE: &str = "remote_connect";
const CONSENT_REQUEST_INVALID: &str = "invalid consent request JSON";
const CONSENT_TEXT_FAILED: &str = "consent text rendering failed";
const CONNECT_INTENT_INVALID: &str = "invalid remote connection intent JSON";
const REMOTE_CONNECT_CODE: &str = "remote_connect";
const NO_CONNECTED_REPOSITORY: &str = "connected host has no repository grant";
const OUTPUT_TIMED_OUT: &str = "remote worker output timed out";
const OUTPUT_SUBSCRIPTION_UNAVAILABLE: &str = "remote worker output subscription unavailable";
const OUTPUT_LIMIT_REACHED: &str = "remote worker output frame limit reached";
const WORKER_FAILED_CODE: &str = "remote_worker_failed";
const OUTPUT_WAIT_LIMIT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_EVENTS: usize = 4096;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkerOutputRun {
    launch: RemoteWorkerLaunch,
    events: Vec<RemoteWorkerOutputEvent>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct HostArgs {
    #[arg(value_parser = crate::parse_text)]
    pub host: String,
    #[arg(long, value_parser = crate::parse_text)]
    pub user: Option<String>,
    #[arg(long, default_value_t = shared_types::remote_connect::SSH_CONFIG_PORT)]
    pub port: u16,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ConnectionArgs {
    #[arg(long, value_parser = crate::parse_text)]
    pub intent: String,
    #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path)]
    pub artifact_dir: PathBuf,
    #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path)]
    pub resource_dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RemoteHostCommand {
    #[command(about = "Connect to an SSH daemon host")]
    Connect {
        #[command(flatten)]
        connection: ConnectionArgs,
    },
    #[command(about = "List SSH configuration hosts")]
    Hosts,
    #[command(about = "List a directory on an SSH host")]
    Directory {
        #[command(flatten)]
        host: HostArgs,
        #[arg(value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Inspect CPU, memory and kernel on an SSH host")]
    Specs {
        #[command(flatten)]
        host: HostArgs,
    },
    #[command(about = "List worker profiles on a connected host")]
    WorkerProfiles {
        #[command(flatten)]
        connection: ConnectionArgs,
    },
    #[command(about = "Launch a worker on a connected host")]
    Launch {
        #[command(flatten)]
        connection: ConnectionArgs,
        #[arg(long, value_parser = crate::parse_text)]
        profile_id: String,
        #[arg(long, value_parser = crate::parse_text)]
        task_id: String,
        #[arg(long, value_parser = crate::parse_text)]
        input: String,
    },
    #[command(about = "Launch a worker and read its scoped output")]
    Output {
        #[command(flatten)]
        connection: ConnectionArgs,
        #[arg(long, value_parser = crate::parse_text)]
        profile_id: String,
        #[arg(long, value_parser = crate::parse_text)]
        task_id: String,
        #[arg(long, value_parser = crate::parse_text)]
        input: String,
    },
    #[command(about = "Acknowledge an active worker output subscription")]
    Ack {
        #[arg(long)]
        subscription: u64,
        #[arg(long)]
        delivered: u64,
    },
    #[command(about = "Inspect and manage daemon deployment consent")]
    Consent {
        #[command(subcommand)]
        command: ConsentCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConsentCommand {
    #[command(about = "Preview the exact daemon deployment request")]
    Prepare {
        #[command(flatten)]
        host: HostArgs,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path)]
        artifact_dir: PathBuf,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path)]
        resource_dir: Option<PathBuf>,
    },
    #[command(about = "Approve a freshly revalidated deployment request")]
    Grant {
        #[arg(long, value_parser = crate::parse_text)]
        request: String,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path)]
        artifact_dir: PathBuf,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path)]
        resource_dir: Option<PathBuf>,
    },
    #[command(about = "Revoke deployment consent for an SSH host")]
    Revoke {
        #[command(flatten)]
        host: HostArgs,
    },
    #[command(about = "List approved SSH daemon deployments")]
    List,
}

pub async fn run(command: RemoteHostCommand) -> Result<Output, Failure> {
    match command {
        RemoteHostCommand::Connect { connection } => {
            let connected = connect(connection).await?;
            let catalog = connected.catalog().clone();
            connected.shutdown().await.map_err(connect_failure)?;
            let mut text = format!("Session {}\n", catalog.session_id().as_str());
            for repository in catalog.repositories() {
                text.push_str(&format!(
                    "{}\t{}\n",
                    repository.label().as_str(),
                    repository.repository_path()
                ));
            }
            Output::new(CONNECT_COMMAND, &catalog, text)
        }
        RemoteHostCommand::Hosts => {
            let hosts = remote_connections::list_ssh_config_hosts_impl().await.map_err(
                |error| match error {
                    SshConfigListingFailure::Task => {
                        Failure::Local(Error::Ipc { detail: SSH_CONFIG_TASK.to_owned() })
                    }
                    SshConfigListingFailure::Config(error) => Failure::Remote {
                        code: SSH_CONFIG_CODE,
                        class: ErrorClass::Unavailable,
                        message: error.to_string(),
                    },
                },
            )?;
            Output::new(HOSTS_COMMAND, &hosts, hosts_text(&hosts))
        }
        RemoteHostCommand::Directory { host, path } => {
            let request = RemoteDirectoryRequest::new(host.host, host.user, host.port, path)
                .map_err(directory_failure)?;
            let listing = remote_connections::list_remote_directory_impl(
                &request,
                remote_connections::discover_ssh_binary,
            )
            .await
            .map_err(|error| match error {
                SshProbeFailure::Setup(error) => Failure::from(error),
                SshProbeFailure::Probe(error) => directory_failure(error),
            })?;
            let mut text = format!("{}\n", listing.path);
            for entry in &listing.entries {
                text.push_str(&format!("{:?}\t{}\n", entry.kind, entry.name));
            }
            Output::new(DIRECTORY_COMMAND, &listing, text)
        }
        RemoteHostCommand::Specs { host } => {
            let request = RemoteHostSpecsRequest::new(host.host, host.user, host.port)
                .map_err(specs_failure)?;
            let specs = remote_connections::remote_host_specs_impl(
                &request,
                remote_connections::discover_ssh_binary,
            )
            .await
            .map_err(|error| match error {
                SshProbeFailure::Setup(error) => Failure::from(error),
                SshProbeFailure::Probe(error) => specs_failure(error),
            })?;
            let text = format!(
                "CPU: {}\nMemory: {} bytes\nKernel: {}\n",
                specs.cpu_count, specs.total_memory_bytes, specs.os_kernel
            );
            Output::new(SPECS_COMMAND, &specs, text)
        }
        RemoteHostCommand::WorkerProfiles { connection } => {
            let connected = connect(connection).await?;
            let endpoint = primary_endpoint(&connected)?;
            let result = connected.list_worker_profiles(&endpoint).await.map_err(worker_failure);
            let closed = connected.shutdown().await.map_err(connect_failure);
            let profiles = settle_remote(result, closed)?;
            let mut text = String::new();
            for profile in &profiles {
                text.push_str(&format!("{}\t{}\n", profile.profile_id, profile.label));
            }
            Output::new(WORKER_PROFILES_COMMAND, &profiles, text)
        }
        RemoteHostCommand::Launch { connection, profile_id, task_id, input } => {
            let connected = connect(connection).await?;
            let endpoint = primary_endpoint(&connected)?;
            let result = connected
                .launch_worker(&endpoint, profile_id, task_id, input)
                .await
                .map_err(worker_failure);
            let closed = connected.shutdown().await.map_err(connect_failure);
            let launch = settle_remote(result, closed)?;
            let text = format!("Worker {}\nLease {}\n", launch.task_id, launch.lease_id);
            Output::new(LAUNCH_COMMAND, &launch, text)
        }
        RemoteHostCommand::Output { connection, profile_id, task_id, input } => {
            let mut connected = connect(connection).await?;
            let mut output = connected.take_worker_output().map_err(connect_failure)?;
            let endpoint = primary_endpoint(&connected)?;
            let launch = connected
                .launch_worker(&endpoint, profile_id, task_id, input)
                .await
                .map_err(worker_failure);
            let events = match launch {
                Ok(launch) => collect_worker_output(&connected, &mut output, launch).await,
                Err(error) => Err(error),
            };
            let closed = connected.shutdown().await.map_err(connect_failure);
            let run = settle_remote(events, closed)?;
            let mut text = format!("Worker {}\n", run.launch.task_id);
            for event in &run.events {
                text.push_str(&format!("{}\t{:?}\n", event.sequence, event.update));
            }
            let mut reply = Output::new(OUTPUT_COMMAND, &run, text)?;
            if let Some(event) = run.events.last()
                && let Some(failure) = worker_output_failure(&event.update)
            {
                reply = reply.with_partial_failure(failure);
            }
            Ok(reply)
        }
        RemoteHostCommand::Ack { subscription: _, delivered: _ } => {
            Err(Error::RemoteTransport { reason: OUTPUT_SUBSCRIPTION_UNAVAILABLE }.into())
        }
        RemoteHostCommand::Consent { command } => consent(command).await,
    }
}

fn worker_output_failure(update: &RemoteWorkerOutputUpdate) -> Option<Failure> {
    let RemoteWorkerOutputUpdate::Finished { outcome } = update else {
        return None;
    };
    let class = match outcome {
        RemoteWorkerOutcome::Exited { code: 0 } => return None,
        RemoteWorkerOutcome::Fenced => ErrorClass::Refused,
        RemoteWorkerOutcome::LaunchFailed => ErrorClass::Unavailable,
        RemoteWorkerOutcome::Exited { .. } | RemoteWorkerOutcome::Signaled { .. } => {
            ErrorClass::Transport
        }
    };
    Some(Failure::Remote { code: WORKER_FAILED_CODE, class, message: format!("{outcome:?}") })
}

async fn collect_worker_output(
    connected: &HeadlessRemoteConnection,
    output: &mut providers_remote::ClientWorkerOutput,
    launch: RemoteWorkerLaunch,
) -> Result<WorkerOutputRun, Failure> {
    let mut owner = OutputOwner::default();
    let subscription = owner.subscribe_channel(Arc::new(|_| Ok(())))?;
    let mut events = Vec::new();
    loop {
        if events.len() >= MAX_OUTPUT_EVENTS {
            return Err(Error::RemoteTransport { reason: OUTPUT_LIMIT_REACHED }.into());
        }
        let frame = tokio::time::timeout(OUTPUT_WAIT_LIMIT, output.next())
            .await
            .map_err(|_| Error::RemoteTransport { reason: OUTPUT_TIMED_OUT })??;
        let event = project(connected.catalog(), &frame).map_err(connect_failure)?;
        if event.lease_id != launch.lease_id {
            continue;
        }
        let finished = matches!(&event.update, RemoteWorkerOutputUpdate::Finished { .. });
        owner.deliver(event.clone()).map_err(connect_failure)?;
        events.push(event);
        owner.acknowledge(subscription.id, events.len() as u64)?;
        if finished {
            return Ok(WorkerOutputRun { launch, events });
        }
    }
}

pub(crate) async fn connect(args: ConnectionArgs) -> Result<HeadlessRemoteConnection, Failure> {
    let intent: RemoteConnectIntent = serde_json::from_str(&args.intent)
        .map_err(|_| Error::Validation { reason: CONNECT_INTENT_INVALID.to_owned() })?;
    let database = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let artifacts = providers_remote::load_daemon_artifact_catalog(
        &args.artifact_dir,
        env!("CARGO_PKG_VERSION"),
    );
    if artifacts.is_empty() {
        return Err(Error::RemoteDaemonArtifactUnavailable.into());
    }
    let consent = Arc::new(DeploymentConsentService::new(
        database,
        artifacts.clone(),
        args.resource_dir.clone(),
        store::DurableGrantee::Cli,
    ));
    let config = SshConnectConfig {
        ssh_binary: remote_connections::discover_ssh_binary()?,
        known_hosts: known_hosts()?,
        artifacts,
        client_version: ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned())?,
        limits: TransportLimits::default(),
        consent,
    };
    remote_connections::connect_headless(config, intent, args.resource_dir)
        .await
        .map_err(connect_failure)
}

fn primary_endpoint(connection: &HeadlessRemoteConnection) -> Result<String, Failure> {
    connection
        .catalog()
        .repositories()
        .first()
        .map(|repository| repository.endpoint().to_owned())
        .ok_or_else(|| Error::RemoteTransport { reason: NO_CONNECTED_REPOSITORY }.into())
}

fn connect_failure(error: shared_errors::RemoteConnectError) -> Failure {
    Failure::Remote {
        code: REMOTE_CONNECT_CODE,
        class: ErrorClass::Transport,
        message: error.to_string(),
    }
}

fn worker_failure(error: RemoteWorkerFailure) -> Failure {
    match error {
        RemoteWorkerFailure::Operation(error) => Failure::from(error),
        RemoteWorkerFailure::Rpc(error) => Failure::from_rpc(*error),
    }
}

pub(crate) fn settle_remote<T>(
    result: Result<T, Failure>,
    closed: Result<(), Failure>,
) -> Result<T, Failure> {
    match (result, closed) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(Failure::Settlement {
            primary: Box::new(primary),
            cleanup: Error::Ipc { detail: cleanup.message() },
        }),
        (Ok(_), Err(error)) => Err(error),
    }
}

async fn consent(command: ConsentCommand) -> Result<Output, Failure> {
    match command {
        ConsentCommand::Prepare { host, artifact_dir, resource_dir } => {
            let service = consent_service(Some(artifact_dir), resource_dir)?;
            let target = consent_target(host)?;
            let request = service
                .preview(target, remote_connections::discover_ssh_binary()?, known_hosts()?)
                .await
                .map_err(consent_failure)?;
            let text = serde_json::to_string_pretty(&request)
                .map_err(|_| Error::Ipc { detail: CONSENT_TEXT_FAILED.to_owned() })?;
            Output::new(CONSENT_PREPARE_COMMAND, &request, format!("{text}\n"))
        }
        ConsentCommand::Grant { request, artifact_dir, resource_dir } => {
            let approved: RemoteDeploymentConsentRequest = serde_json::from_str(&request)
                .map_err(|_| Error::Validation { reason: CONSENT_REQUEST_INVALID.to_owned() })?;
            let service = consent_service(Some(artifact_dir), resource_dir)?;
            let grant = service
                .grant_revalidated(
                    approved,
                    remote_connections::discover_ssh_binary()?,
                    known_hosts()?,
                )
                .await
                .map_err(consent_failure)?;
            let text = serde_json::to_string_pretty(&grant)
                .map_err(|_| Error::Ipc { detail: CONSENT_TEXT_FAILED.to_owned() })?;
            Output::new(CONSENT_GRANT_COMMAND, &grant, format!("{text}\n"))
        }
        ConsentCommand::Revoke { host } => {
            let target = consent_target(host)?;
            let service = consent_service(None, None)?;
            let revoked = service.revoke(&target)?;
            Output::new(CONSENT_REVOKE_COMMAND, &revoked, format!("{revoked}\n"))
        }
        ConsentCommand::List => {
            let service = consent_service(None, None)?;
            let list = service.list()?;
            let mut text = String::new();
            for grant in &list.grants {
                text.push_str(&format!("{}\t{}\n", grant.host, grant.port));
            }
            Output::new(CONSENT_LIST_COMMAND, &list, text)
        }
    }
}

fn consent_service(
    artifact_dir: Option<PathBuf>,
    resource_dir: Option<PathBuf>,
) -> Result<DeploymentConsentService, Failure> {
    let database = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let artifacts = match artifact_dir {
        Some(directory) => {
            let artifacts = providers_remote::load_daemon_artifact_catalog(
                &directory,
                env!("CARGO_PKG_VERSION"),
            );
            if artifacts.is_empty() {
                return Err(Error::RemoteDaemonArtifactUnavailable.into());
            }
            artifacts
        }
        None => Vec::new(),
    };
    Ok(DeploymentConsentService::new(database, artifacts, resource_dir, store::DurableGrantee::Cli))
}

fn consent_target(host: HostArgs) -> Result<RemoteDeploymentTarget, Failure> {
    RemoteDeploymentTarget::new(host.host, host.user, host.port)
        .map_err(|error| Error::Validation { reason: error.to_string() }.into())
}

fn known_hosts() -> Result<PathBuf, Failure> {
    providers_remote::user_known_hosts().map_err(directory_failure)
}

fn consent_failure(error: ConsentPreviewFailure) -> Failure {
    match error {
        ConsentPreviewFailure::Operation(error) => Failure::from(error),
        ConsentPreviewFailure::Discovery(error) => Failure::Remote {
            code: CONSENT_DISCOVERY_CODE,
            class: ErrorClass::Transport,
            message: error.to_string(),
        },
    }
}

fn hosts_text(hosts: &SshConfigHosts) -> String {
    let mut text = String::new();
    for host in &hosts.hosts {
        text.push_str(&host.alias);
        if let Some(hostname) = &host.hostname {
            text.push_str(&format!("\t{hostname}"));
        }
        if let Some(user) = &host.user {
            text.push_str(&format!("\t{user}"));
        }
        if let Some(port) = host.port {
            text.push_str(&format!("\t{port}"));
        }
        text.push('\n');
    }
    text
}

fn directory_failure(error: SshDirectoryError) -> Failure {
    let class = match error {
        SshDirectoryError::InvalidRequest { .. } => ErrorClass::InvalidInput,
        SshDirectoryError::DirectoryMissing => ErrorClass::NotFound,
        SshDirectoryError::AuthenticationFailed => ErrorClass::Credential,
        SshDirectoryError::PermissionDenied | SshDirectoryError::PathRefused => ErrorClass::Refused,
        SshDirectoryError::HostTrustUnusable { .. }
        | SshDirectoryError::HostKeyUnverified
        | SshDirectoryError::UnsupportedHost => ErrorClass::Unavailable,
        _ => ErrorClass::Transport,
    };
    Failure::Remote { code: SSH_DIRECTORY_CODE, class, message: error.to_string() }
}

fn specs_failure(error: SshHostSpecsError) -> Failure {
    let class = match error {
        SshHostSpecsError::InvalidRequest { .. } => ErrorClass::InvalidInput,
        SshHostSpecsError::AuthenticationFailed => ErrorClass::Credential,
        SshHostSpecsError::HostTrustUnusable { .. }
        | SshHostSpecsError::HostKeyUnverified
        | SshHostSpecsError::UnsupportedHost => ErrorClass::Unavailable,
        _ => ErrorClass::Transport,
    };
    Failure::Remote { code: SSH_SPECS_CODE, class, message: error.to_string() }
}
