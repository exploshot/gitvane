use crate::data_dir;
use crate::reply::{Failure, Output};
use clap::{Args, Subcommand};
use gitvane_core::remote_connections::{
    self, SSH_DIRECTORY_CODE, SshConfigListingFailure, SshProbeFailure,
};
use gitvane_core::remote_connections::{
    HeadlessRemoteConnection, ReleaseTransportError, ReleaseTransportInputs,
};
use gitvane_core::remote_consent::{ConsentPreviewFailure, DeploymentConsentService};
use gitvane_core::remote_reopen::SessionRemoteReopener;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, ErrorClass, SshDirectoryError, SshHostSpecsError};
use shared_types::remote_connect::{RemoteConnectIntent, RemoteConnectionCatalog};
use shared_types::remote_connect::{RemoteDirectoryRequest, SshConfigHosts};
use shared_types::remote_consent::{
    RemoteDeploymentConsentRequest, RemoteDeploymentTarget, ResourceBundleStatus,
};
use shared_types::remote_host_specs::RemoteHostSpecsRequest;
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::dashboard_reopen::RemoteReopener;
use workspace_runtime::live_control::LiveConnection;

const HOSTS_COMMAND: &str = "remote-host.hosts";
const DIRECTORY_COMMAND: &str = "remote-host.directory";
const SPECS_COMMAND: &str = "remote-host.specs";
const CONNECT_COMMAND: &str = "remote-host.connect";
const REOPEN_COMMAND: &str = "remote-host.reopen";
const REOPEN_TEXT: &str = "reopened\n";
const CONSENT_PREPARE_COMMAND: &str = "remote-host.consent.prepare";
const CONSENT_GRANT_COMMAND: &str = "remote-host.consent.grant";
const CONSENT_REVOKE_COMMAND: &str = "remote-host.consent.revoke";
const CONSENT_LIST_COMMAND: &str = "remote-host.consent.list";
const SSH_CONFIG_CODE: &str = "ssh_config";
const SSH_SPECS_CODE: &str = "ssh_host_specs";
const SSH_CONFIG_TASK: &str = "SSH config listing task failed";
const CONSENT_DISCOVERY_CODE: &str = "remote_connect";
const CONSENT_REQUEST_INVALID: &str = "invalid consent request JSON";
const CONSENT_TEXT_FAILED: &str = "consent text rendering failed";
const CONNECT_INTENT_INVALID: &str = "invalid remote connection intent JSON";
const CONNECT_PROBE_KIND: &str = "probe";
const CONNECT_PROBE_SUCCEEDED: &str = "Connection probe succeeded\n";
const RESOURCE_BUNDLE_LABEL: &str = "Resource bundle";
const RESOURCE_BUNDLE_UNKNOWN: &str = "unknown";
const RESOURCE_BUNDLE_MISSING: &str = "missing";
const RESOURCE_BUNDLE_FAILED_VERIFICATION: &str = "failed verification";
const RESOURCE_BUNDLE_AVAILABLE: &str = "available";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostProbe {
    kind: &'static str,
    resource_bundle_status: ResourceBundleStatus,
    repositories: Vec<RemoteHostProbeRepository>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteHostProbeRepository {
    label: String,
    repository_path: String,
}

impl RemoteHostProbe {
    pub fn from_catalog(
        catalog: &RemoteConnectionCatalog,
        resource_bundle_status: ResourceBundleStatus,
    ) -> Self {
        let repositories = catalog
            .repositories()
            .iter()
            .map(|repository| RemoteHostProbeRepository {
                label: repository.label().as_str().to_owned(),
                repository_path: repository.repository_path().to_owned(),
            })
            .collect();
        Self { kind: CONNECT_PROBE_KIND, resource_bundle_status, repositories }
    }

    pub fn text(&self) -> String {
        let mut text = CONNECT_PROBE_SUCCEEDED.to_owned();
        text.push_str(&format!(
            "{RESOURCE_BUNDLE_LABEL}: {}\n",
            resource_bundle_text(self.resource_bundle_status)
        ));
        for repository in &self.repositories {
            text.push_str(&format!("{}\t{}\n", repository.label, repository.repository_path));
        }
        text
    }
}

fn resource_bundle_text(status: ResourceBundleStatus) -> &'static str {
    match status {
        ResourceBundleStatus::Unknown => RESOURCE_BUNDLE_UNKNOWN,
        ResourceBundleStatus::Missing => RESOURCE_BUNDLE_MISSING,
        ResourceBundleStatus::FailedVerification => RESOURCE_BUNDLE_FAILED_VERIFICATION,
        ResourceBundleStatus::Available => RESOURCE_BUNDLE_AVAILABLE,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConsentPreview {
    target: RemoteDeploymentTarget,
    request: RemoteDeploymentConsentRequest,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConsentRevocation {
    key: String,
    revoked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReopenedRemote {
    reopened: bool,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ReopenArgs {
    #[arg(value_parser = crate::parse_text, help = "Recent remote repository path to reopen")]
    pub path: String,
    #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing deployment artifacts")]
    pub artifact_dir: PathBuf,
    #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing host resources")]
    pub resource_dir: Option<PathBuf>,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct HostArgs {
    #[arg(value_parser = crate::parse_text, help = "Remote host to inspect or control")]
    pub host: String,
    #[arg(long, value_parser = crate::parse_text, help = "User name on the remote host")]
    pub user: Option<String>,
    #[arg(long, default_value_t = shared_types::remote_connect::SSH_CONFIG_PORT, help = "Remote host port")]
    pub port: u16,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ConnectionArgs {
    #[arg(long, value_parser = crate::parse_text, help = "JSON remote connection intent")]
    pub intent: String,
    #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing deployment artifacts")]
    pub artifact_dir: PathBuf,
    #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing host resources")]
    pub resource_dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RemoteHostCommand {
    #[command(about = "Probe an SSH daemon host and report its repositories")]
    Connect {
        #[command(flatten)]
        connection: ConnectionArgs,
    },
    #[command(about = "Reopen a recent remote repository")]
    Reopen {
        #[command(flatten)]
        reopen: ReopenArgs,
    },
    #[command(about = "List SSH configuration hosts")]
    Hosts,
    #[command(about = "List a directory on an SSH host")]
    Directory {
        #[command(flatten)]
        host: HostArgs,
        #[arg(value_parser = crate::parse_text, help = "Filesystem path to inspect")]
        path: String,
    },
    #[command(about = "Inspect CPU, memory and kernel on an SSH host")]
    Specs {
        #[command(flatten)]
        host: HostArgs,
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
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing deployment artifacts")]
        artifact_dir: PathBuf,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing host resources")]
        resource_dir: Option<PathBuf>,
    },
    #[command(about = "Approve a freshly revalidated deployment request")]
    Grant {
        #[arg(long, value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing deployment artifacts")]
        artifact_dir: PathBuf,
        #[arg(long, value_name = "DIRECTORY", value_parser = crate::parse_path, help = "Directory containing host resources")]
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
            let probe = RemoteHostProbe::from_catalog(
                connected.catalog(),
                connected.resource_bundle_status(),
            );
            connected.shutdown().await.map_err(connect_failure)?;
            Output::new(CONNECT_COMMAND, &probe, probe.text())
        }
        RemoteHostCommand::Reopen { reopen: args } => reopen(args).await,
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
        RemoteHostCommand::Consent { command } => consent(command).await,
    }
}

pub(crate) fn live_connection(args: ConnectionArgs) -> Result<LiveConnection, Failure> {
    let intent: RemoteConnectIntent = serde_json::from_str(&args.intent)
        .map_err(|_| Error::Validation { reason: CONNECT_INTENT_INVALID.to_owned() })?;
    Ok(LiveConnection {
        intent,
        artifact_dir: args.artifact_dir,
        resource_dir: args.resource_dir,
        data_dir: data_dir::app_data_dir()?,
    })
}

pub(crate) async fn connect(args: ConnectionArgs) -> Result<HeadlessRemoteConnection, Failure> {
    let intent: RemoteConnectIntent = serde_json::from_str(&args.intent)
        .map_err(|_| Error::Validation { reason: CONNECT_INTENT_INVALID.to_owned() })?;
    let transport = release_transport(args.artifact_dir, args.resource_dir)?;
    remote_connections::connect_headless_staged(&transport.config, intent)
        .await
        .map_err(connect_failure)
}

async fn reopen(args: ReopenArgs) -> Result<Output, Failure> {
    let transport = release_transport(args.artifact_dir, args.resource_dir)?;
    let reopener = SessionRemoteReopener::staged(Arc::new(transport.config));
    reopener.connect(args.path).await.map_err(connect_failure)?;
    reopener.shutdown_all().await.map_err(connect_failure)?;
    Output::new(REOPEN_COMMAND, &ReopenedRemote { reopened: true }, REOPEN_TEXT.to_owned())
}

fn release_transport(
    artifact_dir: PathBuf,
    resource_dir: Option<PathBuf>,
) -> Result<remote_connections::ConsentedTransport, Failure> {
    let database = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let catalog = providers_remote::load_daemon_artifact_catalog(
        &artifact_dir,
        shared_errors::ResourceDirectorySource::Argument,
        env!("CARGO_PKG_VERSION"),
    );
    let rejected_artifacts = catalog.rejected.clone();
    let artifact_search = catalog.search.clone();
    let artifacts = catalog.require_artifacts()?;
    remote_connections::consented_release_transport(ReleaseTransportInputs {
        database,
        artifacts,
        rejected_artifacts,
        artifact_search,
        resource_dir,
        grantee: store::DurableGrantee::Cli,
    })
    .map_err(release_transport_failure)
}

pub fn release_transport_failure(error: ReleaseTransportError) -> Failure {
    match error {
        ReleaseTransportError::ClientVersion(error) => Failure::from(error),
    }
}

pub fn connect_failure(error: shared_errors::RemoteConnectError) -> Failure {
    let (code, class) = error.typed_code_class();
    Failure::Remote { code, class, message: error.to_string() }
}

async fn consent(command: ConsentCommand) -> Result<Output, Failure> {
    match command {
        ConsentCommand::Prepare { host, artifact_dir, resource_dir } => {
            let known_hosts = known_hosts()?;
            let service = consent_service(Some(artifact_dir), resource_dir)?;
            let target = consent_target(host)?;
            let request = service
                .preview(target.clone(), remote_connections::discover_ssh_binary()?, known_hosts)
                .await
                .map_err(consent_failure)?;
            let preview = ConsentPreview { target, request };
            let text = serde_json::to_string_pretty(&preview)
                .map_err(|_| Error::Ipc { detail: CONSENT_TEXT_FAILED.to_owned() })?;
            Output::new(CONSENT_PREPARE_COMMAND, &preview, format!("{text}\n"))
        }
        ConsentCommand::Grant { request, artifact_dir, resource_dir } => {
            let approved: ConsentPreview = serde_json::from_str(&request)
                .map_err(|_| Error::Validation { reason: CONSENT_REQUEST_INVALID.to_owned() })?;
            let service = consent_service(Some(artifact_dir), resource_dir)?;
            let grant = service
                .grant_revalidated(
                    approved.request,
                    approved.target,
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
            let target = providers_remote::resolve_ssh_deployment_target(
                &remote_connections::discover_ssh_binary()?,
                &consent_target(host)?,
            )
            .map_err(|error| consent_failure(ConsentPreviewFailure::Discovery(error)))?;
            let service = consent_service(None, None)?;
            let revoked = service.revoke(&target)?;
            let result = ConsentRevocation { key: target.consent_key(), revoked };
            Output::new(CONSENT_REVOKE_COMMAND, &result, format!("{}\t{}\n", result.key, revoked))
        }
        ConsentCommand::List => {
            let service = consent_service(None, None)?;
            let list = service.list()?;
            let mut text = String::new();
            for grant in &list.grants {
                let host_keys = grant.host_keys.join(",");
                text.push_str(&format!("{}\t{host_keys}\n", grant.consent_key()));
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
    let (artifacts, rejected_artifacts, artifact_search) = match artifact_dir {
        Some(directory) => {
            let catalog = providers_remote::load_daemon_artifact_catalog(
                &directory,
                shared_errors::ResourceDirectorySource::Argument,
                env!("CARGO_PKG_VERSION"),
            );
            let rejected = catalog.rejected.clone();
            let search = catalog.search.clone();
            (catalog.require_artifacts()?, rejected, search)
        }
        None => (Vec::new(), Vec::new(), Default::default()),
    };
    Ok(DeploymentConsentService::new(database, artifacts, resource_dir, store::DurableGrantee::Cli)
        .with_rejected_artifacts(rejected_artifacts)
        .with_artifact_search(artifact_search))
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

pub fn directory_failure(error: SshDirectoryError) -> Failure {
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
