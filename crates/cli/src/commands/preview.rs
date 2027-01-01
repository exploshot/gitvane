use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::{Subcommand, ValueEnum};
use gitvane_core::agent_run_egress::install_gateways;
use gitvane_core::deployed_preview::deployed_preview;
use gitvane_core::preview_images::PreviewImages;
use gitvane_core::preview_values::preview_values;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass};
use shared_types::preview::PreviewCommand as GuestCommand;
use shared_types::preview::{
    PreviewApproval, PreviewComparison, PreviewComparisonIdentityOutcome, PreviewComparisonOutcome,
    PreviewComparisonSide, PreviewConfigurationEdit, PreviewConfigurationOutcome,
    PreviewExportOutcome, PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization,
    PreviewMappingOutcome, PreviewMappingSessionResult, PreviewMappingUnavailable, PreviewPhase,
    PreviewProposal, PreviewProposalLayer, PreviewRouteAvailability, PreviewRouteReport,
    PreviewRouteSession, PreviewSession, PreviewSessionOutcome, PreviewSettings,
    PreviewSettingsOutcome, PreviewStartOutcome, PreviewTeardownReport, PreviewTeardownSession,
    PreviewUnavailable, StartPreviewRequest, validate_preview_route,
};
use shared_types::preview_backend::PreviewBackend;
use shared_types::preview_images::PreviewImagesState;
use shared_types::repository_configuration::ResolutionContext;
use store::RecordId;
use texts::errors::shown;
use workspace_runtime::interrupt::Signals;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::preview::{
    PREVIEW_COMPARISON_ON_DEMAND_SESSIONS, PREVIEW_LIVENESS_UNKNOWN, PreviewPairStart,
    PreviewService, active_preview_session_count, cleanup_pending, comparison_session_capacity,
    session_active,
};
use workspace_runtime::preview_adapter::existing_source_paths;
use workspace_runtime::preview_guest_layers::PreviewGuestLayers;
use workspace_runtime::preview_images::preview_image_plan;
use workspace_runtime::preview_setup::{PreviewSetup, PreviewSetupChange, PreviewValueState};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

use crate::GlobalArgs;
use crate::commands::insights::{linked_for_target, provider_repository};
use crate::copy;
use crate::reply::{Failure, Output};
use crate::target::Target;

const SOURCES_COMMAND: &str = "preview.sources";
const MAPPING_COMMAND: &str = "preview.mapping";
const MAPPING_ABOUT: &str = "Show changed file source to rendered mapping";
const SOURCES_ABOUT: &str = "Inspect changed source files in a preview revision";
const ROOT_HELP: &str = "Directory containing the immutable preview revision";
const PATH_HELP: &str = "Changed file relative to the preview revision";
const ABSENT_TEXT: &str = "absent\n";
const CONFIG_SHOW: &str = "preview.config.show";
const CONFIG_PROPOSE: &str = "preview.config.propose";
const CONFIG_AUTHORIZE: &str = "preview.config.authorize";
const CONFIG_DETECT: &str = "preview.config.detect";
const CONFIG_APPROVE: &str = "preview.config.approve";
const CONFIG_EDIT: &str = "preview.config.edit";
const BACKEND_HELP: &str = "Test backend the page calls: https, or http on localhost";
const BACKEND_ENV_HELP: &str = "Variable that hands the test backend to the start command";
const CONFIG_EXPORT: &str = "preview.export";
const EXPORT_ABOUT: &str = "Export review preview configuration into this repository";
const INVALID_PR: &str =
    "a preview needs the id of a pull request from a connected account, see `gv pr list`";
const DEPLOYED: &str = "preview.deployed";
const DEPLOYED_ABOUT: &str = "Show the address the provider deployed for a pull request";
const IDENTITY: &str = "preview.identity";
const START: &str = "preview.start";
const STATUS: &str = "preview.status";
const STOP: &str = "preview.stop";
const LOGS: &str = "preview.logs";
const ENDPOINT: &str = "preview.endpoint";
const COMPARE: &str = "preview.compare";
const ROUTE: &str = "preview.route";
const SETUP: &str = "preview.setup";
const NO_START_SCRIPT: &str = "none";
const SETUP_SCRIPT_HELP: &str = "Start script of the project to run, or none";
const SETUP_ABOUT: &str = "Show and set what a pull request preview needs to start its backend";
const SETUP_DOCKERFILE_HELP: &str =
    "Dockerfile that builds an image without a registry; an empty path takes it from a registry";
const SETUP_VALUES_HELP: &str = "Take the missing values from a file of NAME=value lines";
const SETUP_SAVE_HELP: &str =
    "Let the code of this pull request read the kept values, without changing anything else";
const INVALID_IMAGE_DOCKERFILE: &str = "write the image and its Dockerfile as IMAGE=PATH";
const NOT_SET: &str = "-";
const INVALID_COMMAND_LINE: &str = "the command is empty, too long or has an open quote";
const INVALID_ROUTE: &str = "invalid preview route";
const IMAGES: &str = "preview.images";
const IMAGES_ABOUT: &str = "Show, approve and download the images of the compose services";
const APPROVE_IMAGES_HELP: &str =
    "Allow the listed images and registry hosts, named by the digest shown with them";
const INVALID_UNAVAILABLE_CAUSE: &str = "preview unavailable cause must be a string";
const INVALID_IDENTITY: &str = "identity must be a PreviewIdentity JSON object";
const INVALID_LAYERS: &str = "layers must be a PreviewProposalLayer JSON array";
const INVALID_CONTEXT: &str = "context must be a ResolutionContext JSON object";
const INVALID_AUTHORIZATION: &str = "authorization must be a PreviewLocalAuthorization JSON object";
const PREVIEW_RESOURCE_DIR_ENV: &str = "GITVANE_PREVIEW_RESOURCE_DIR";
const MACOS_BUNDLE_RESOURCES: &str = "../Resources";
const LINUX_BUNDLE_RESOURCES: &str = "../lib/GitVane";
const RUNNING_EVENT: &str = "running";
const LOG_EVENT: &str = "log";
const SESSION_ID_MISSING: &str = "preview VM session id is unavailable";
const LOG_POSITION_UNAVAILABLE: &str = "preview log position is unavailable";
const PREVIEW_STREAM_INTERVAL: Duration = Duration::from_secs(1);
const PREVIEW_STOP_TIMEOUT: Duration = Duration::from_secs(10);

struct ComparisonSource {
    repository_path: String,
    common: PathBuf,
    directory: PathBuf,
    store: Arc<store::SqlStore>,
    comparison: PreviewComparison,
    causes: Vec<String>,
}

fn guest_layers(
    store: &Arc<store::SqlStore>,
    directory: &Path,
) -> Result<Arc<dyn PreviewGuestLayers>, Error> {
    Ok(Arc::new(gitvane_core::guest_layers::preview_layers(
        Arc::clone(store),
        GitScheduler::new(Default::default())?,
        directory.to_path_buf(),
    )))
}

fn session_exit_class(session: &PreviewSession, must_be_stopped: bool) -> Option<ErrorClass> {
    (session.phase == PreviewPhase::Failed
        || session.cleanup_error
        || session.snapshot_residue == Some(true)
        || (must_be_stopped
            && (session.phase != PreviewPhase::Stopped || session.guest_running == Some(true))))
    .then_some(ErrorClass::Unavailable)
}

pub fn foreground_session_complete(session: &PreviewSession) -> bool {
    session.phase == PreviewPhase::Stopped
        || (session.phase == PreviewPhase::Failed && !cleanup_pending(session))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunningEvent {
    event: &'static str,
    session_id: String,
    endpoint: Option<String>,
    page_url: Option<String>,
    session: PreviewSession,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogEvent<'a> {
    event: &'static str,
    session_id: &'a str,
    bytes: &'a [u8],
    dropped_log_bytes: u64,
}

pub fn new_preview_log_bytes(session: &PreviewSession, seen: u64) -> Result<(&[u8], u64), Error> {
    let start = usize::try_from(seen.saturating_sub(session.dropped_log_bytes))
        .map_err(|_| Error::Ipc { detail: LOG_POSITION_UNAVAILABLE.to_owned() })?
        .min(session.logs.len());
    let next = session
        .dropped_log_bytes
        .checked_add(
            u64::try_from(session.logs.len())
                .map_err(|_| Error::Ipc { detail: LOG_POSITION_UNAVAILABLE.to_owned() })?,
        )
        .ok_or_else(|| Error::Ipc { detail: LOG_POSITION_UNAVAILABLE.to_owned() })?;
    Ok((&session.logs[start..], next))
}

fn resource_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(PREVIEW_RESOURCE_DIR_ENV) {
        return Some(PathBuf::from(path));
    }
    let executable = std::env::current_exe().and_then(|path| path.canonicalize()).ok()?;
    let directory = executable.parent()?;
    [directory.join(MACOS_BUNDLE_RESOURCES), directory.join(LINUX_BUNDLE_RESOURCES)]
        .into_iter()
        .find(|path| path.is_dir())
        .or(Some(directory.to_path_buf()))
}

fn emitted(
    output: Output,
    emit: &mut impl FnMut(Output) -> Result<(), Failure>,
) -> Result<u8, Failure> {
    let code = output.exit_code();
    emit(output)?;
    Ok(code)
}

async fn start_or_cancel<T>(
    service: &PreviewService,
    start: impl Future<Output = shared_errors::Result<T>>,
    signals: &mut Signals,
) -> (shared_errors::Result<T>, bool) {
    let mut start = std::pin::pin!(start);
    let mut cancelled = false;
    loop {
        let exit_status = tokio::select! {
            outcome = &mut start => return (outcome, cancelled),
            exit_status = signals.received() => exit_status,
        };
        match service.stop_every() {
            Ok(true) => {}
            Ok(false) => std::process::exit(exit_status),
            Err(error) => eprintln!("{error}"),
        }
        cancelled = true;
    }
}

pub async fn run_foreground_start(
    identity_text: &str,
    global: &GlobalArgs,
    mut emit: impl FnMut(Output) -> Result<(), Failure>,
) -> Result<u8, Failure> {
    let identity: PreviewIdentity = parse(identity_text, INVALID_IDENTITY)?;
    let repository_path = match location_or_unavailable(
        selected_repository(global, &identity),
        START,
        PreviewUnavailable::Repository,
    )? {
        Ok(path) => path,
        Err(output) => return emitted(output, &mut emit),
    };
    let directory = crate::data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&directory)?);
    if let PreviewStartOutcome::Unavailable(reason) = PreviewService::peer(Arc::clone(&store))
        .with_repository_scope(scoped_repository(&repository_path)?)
        .start(StartPreviewRequest {
            repository_path: repository_path.clone(),
            identity: identity.clone(),
        })
        .await?
        && reason != PreviewUnavailable::GuestRuntime
    {
        return emitted(unavailable_for(START, reason)?, &mut emit);
    }
    if resource_dir().is_none() {
        return emitted(unavailable_for(START, PreviewUnavailable::Sidecars)?, &mut emit);
    }
    let mut signals = Signals::listen()?;
    let service = local_service(&store, &directory)?
        .with_repository_scope(scoped_repository(&repository_path)?);
    let request = StartPreviewRequest { repository_path, identity: identity.clone() };
    let (outcome, cancelled) =
        start_or_cancel(&service, service.start(request), &mut signals).await;
    let (outcome, start_cause) = recover_preview(outcome, PreviewStartOutcome::Unavailable)?;
    if cancelled {
        if let PreviewStartOutcome::Session(session) = &outcome {
            service.stop(identity.clone(), session.generation)?;
        }
        return emitted(session_output(START, service.session(identity)?, false)?, &mut emit);
    }
    let session = match outcome {
        PreviewStartOutcome::Session(session) => session,
        PreviewStartOutcome::Unavailable(reason) => {
            return emitted(
                unavailable(START, &PreviewStartOutcome::Unavailable(reason), reason)?
                    .with_warning(start_cause),
                &mut emit,
            );
        }
    };
    let record = store.get_durable_preview_session(identity.clone())?;
    let session_id = match record.and_then(|record| record.session_id) {
        Some(session_id) => session_id,
        None => {
            service.stop(identity, session.generation)?;
            return Err(Error::Ipc { detail: SESSION_ID_MISSING.to_owned() }.into());
        }
    };
    let generation = session.generation;
    let endpoint = session.endpoint.clone();
    let page_url = match service.bootstrap_url(&identity, generation) {
        Ok(page_url) => page_url,
        Err(error) => {
            service.stop(identity, generation)?;
            return Err(error.into());
        }
    };
    let text = format!("{session_id}\n{}\n", endpoint_text(page_url.as_deref()));
    emit(Output::new(
        START,
        &RunningEvent {
            event: RUNNING_EVENT,
            session_id: session_id.clone(),
            endpoint,
            page_url,
            session,
        },
        text,
    )?)?;
    let mut seen = 0_u64;
    let mut interval = tokio::time::interval(PREVIEW_STREAM_INTERVAL);
    loop {
        let mut stop_cause: Option<String> = None;
        let outcome = tokio::select! {
            _ = interval.tick() => service.session(identity.clone())?,
            _ = signals.received() => {
                let (outcome, recovered) = recover_preview(
                    service.stop(identity.clone(), generation),
                    PreviewSessionOutcome::Unavailable,
                )?;
                stop_cause = recovered;
                outcome
            }
        };
        let current = match outcome {
            PreviewSessionOutcome::Session(current) => current,
            ended => {
                return emitted(
                    session_output(START, ended, false)?.with_warning(stop_cause),
                    &mut emit,
                );
            }
        };
        let (bytes, next) = new_preview_log_bytes(&current, seen)?;
        if !bytes.is_empty() {
            emit(Output::new(
                START,
                &LogEvent {
                    event: LOG_EVENT,
                    session_id: &session_id,
                    bytes,
                    dropped_log_bytes: current.dropped_log_bytes,
                },
                String::from_utf8_lossy(bytes).into_owned(),
            )?)?;
        }
        seen = next;
        if foreground_session_complete(&current) {
            return Ok(match session_exit_class(&current, true) {
                Some(class) => crate::reply::exit_code(class),
                None => crate::reply::EXIT_SUCCESS,
            });
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewCommand {
    #[command(about = MAPPING_ABOUT)]
    Mapping,
    #[command(about = SOURCES_ABOUT)]
    Sources {
        #[arg(value_name = "REVISION_ROOT", value_parser = crate::parse_path, help = ROOT_HELP)]
        revision_root: PathBuf,
        #[arg(long = "changed-path", value_name = "PATH", help = PATH_HELP, value_parser = crate::parse_text)]
        changed_paths: Vec<String>,
    },
    #[command(about = DEPLOYED_ABOUT)]
    Deployed {
        #[arg(help = "Pull request number")]
        number: u64,
    },
    #[command(about = "Resolve a pull request preview identity")]
    Identity {
        #[arg(value_parser = crate::parse_text, help = "Pull request identifier")]
        pull_request_id: String,
        #[arg(value_parser = crate::parse_text, help = "Exact preview revision")]
        revision: String,
    },
    #[command(about = "Inspect and configure preview proposals")]
    Config {
        #[command(subcommand)]
        command: PreviewConfigCommand,
    },
    #[command(about = EXPORT_ABOUT)]
    Export {
        #[arg(help = "Pull request identifier")]
        pr: String,
    },
    #[command(about = "Start a preview session")]
    Start {
        #[arg(value_parser = crate::parse_text, help = "Preview identity as JSON")]
        identity: String,
    },
    #[command(about = IMAGES_ABOUT)]
    Images {
        #[arg(help = "Pull request identifier")]
        pr: String,
        #[arg(long, value_name = "DIGEST", help = APPROVE_IMAGES_HELP)]
        approve: Option<String>,
        #[arg(long, help = "Download the images from the approved registry hosts")]
        fetch: bool,
    },
    #[command(about = SETUP_ABOUT)]
    Setup {
        #[arg(help = "Pull request identifier")]
        pr: String,
        #[arg(long, value_name = "PATH", value_parser = crate::parse_text, help = "Compose file to use")]
        compose: Option<String>,
        #[arg(long = "dockerfile", value_name = "IMAGE=PATH", value_parser = parse_image_dockerfile, help = SETUP_DOCKERFILE_HELP)]
        dockerfiles: Vec<(String, String)>,
        #[arg(long, value_name = "PATH", value_parser = crate::parse_text, help = SETUP_SCRIPT_HELP)]
        start_script: Option<String>,
        #[arg(long, help = "Create the missing passwords, secrets and salts")]
        create: bool,
        #[arg(long, value_name = "PATH", value_parser = crate::parse_path, help = SETUP_VALUES_HELP)]
        values_file: Option<PathBuf>,
        #[arg(long, help = SETUP_SAVE_HELP)]
        save: bool,
    },
    #[command(about = "Show a preview session")]
    Status {
        #[arg(value_parser = crate::parse_text, help = "Preview identity as JSON")]
        identity: String,
    },
    #[command(about = "Stop a preview session")]
    Stop {
        #[arg(value_parser = crate::parse_text, help = "Preview session identifier")]
        session_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Second preview session identifier")]
        other: Option<String>,
    },
    #[command(about = "Show preview session logs")]
    Logs {
        #[arg(value_parser = crate::parse_text, help = "Preview session identifier")]
        session_id: String,
    },
    #[command(about = "Show the live preview endpoint")]
    Endpoint {
        #[arg(value_parser = crate::parse_text, help = "Preview session identifier")]
        session_id: String,
    },
    #[command(about = "Prepare exact base and head preview sessions")]
    Compare {
        #[arg(value_parser = crate::parse_text, help = "Pull request identifier")]
        pull_request_id: String,
        #[arg(long, value_enum, default_value = "after", help = "Comparison side to launch first")]
        side: ComparisonSide,
    },
    #[command(about = "Probe a route for one or two preview sessions")]
    Route {
        #[arg(value_parser = crate::parse_text, help = "Preview session identifier")]
        session_id: String,
        #[arg(value_parser = crate::parse_text, help = "Route path to probe")]
        path: String,
        #[arg(long, value_parser = crate::parse_text, help = "Second preview session identifier")]
        other: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ComparisonSide {
    Before,
    After,
}

pub fn comparison_launch_sides(requested: ComparisonSide, capacity: usize) -> Vec<ComparisonSide> {
    let ordered = match requested {
        ComparisonSide::Before => [ComparisonSide::Before, ComparisonSide::After],
        ComparisonSide::After => [ComparisonSide::After, ComparisonSide::Before],
    };
    ordered.into_iter().take(capacity).collect()
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewConfigCommand {
    #[command(about = "Show resolved preview configuration")]
    Show {
        #[arg(value_parser = crate::parse_text, help = "Preview identity as JSON or pull request identifier")]
        identity: String,
    },
    #[command(about = "Detect a preview proposal for a pull request")]
    Detect {
        #[arg(help = "Pull request identifier")]
        pr: String,
    },
    #[command(about = "Approve a detected pull request preview proposal")]
    Approve {
        #[arg(help = "Pull request identifier")]
        pr: String,
        #[arg(help = "Digest of the proposal to approve")]
        expected_proposal_digest: String,
        #[arg(
            long,
            help = "Allow the install hosts outside the known registries, after approving the proposal"
        )]
        hosts: bool,
    },
    #[command(
        about = "Change .gitvane/preview.yaml and use it for a pull request preview; saving removes comments from the file"
    )]
    Edit {
        #[arg(help = "Pull request identifier")]
        pr: String,
        #[arg(long, value_parser = parse_command_line, help = "Command that starts the app")]
        start: Option<GuestCommand>,
        #[arg(long, value_parser = parse_command_line, help = "Command that installs the dependencies")]
        install: Option<GuestCommand>,
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..), help = "Port the app listens on")]
        port: Option<u16>,
        #[arg(long, value_parser = crate::parse_text, help = "Name of an environment variable the app needs; repeat for more, replaces the current names")]
        env: Vec<String>,
        #[arg(long, conflicts_with = "env", help = "Remove all environment names")]
        no_env: bool,
        #[arg(long, requires = "backend_env", value_parser = crate::parse_text, help = BACKEND_HELP)]
        backend: Option<String>,
        #[arg(long, requires = "backend", value_parser = crate::parse_text, help = BACKEND_ENV_HELP)]
        backend_env: Option<String>,
        #[arg(long, conflicts_with = "backend", help = "Remove the test backend")]
        no_backend: bool,
    },
    #[command(about = "Save preview proposal layers")]
    Propose {
        #[arg(value_parser = crate::parse_text, help = "Preview identity as JSON")]
        identity: String,
        #[arg(value_parser = crate::parse_text, help = "Proposal layers as JSON")]
        layers: String,
        #[arg(value_parser = crate::parse_text, help = "Resolution context as JSON")]
        context: String,
    },
    #[command(about = "Authorize a local preview configuration")]
    Authorize {
        #[arg(value_parser = crate::parse_text, help = "Preview identity as JSON")]
        identity: String,
        #[arg(value_parser = crate::parse_text, help = "Local authorization as JSON")]
        authorization: String,
    },
}

fn parse_image_dockerfile(value: &str) -> Result<(String, String), &'static str> {
    let (image, dockerfile) = value.split_once('=').ok_or(INVALID_IMAGE_DOCKERFILE)?;
    Ok((image.to_owned(), dockerfile.to_owned()))
}

fn parse_command_line(line: &str) -> Result<GuestCommand, &'static str> {
    GuestCommand::parse_line(line).map_err(|_| INVALID_COMMAND_LINE)
}

fn parse<T: DeserializeOwned>(value: &str, reason: &'static str) -> Result<T, Failure> {
    serde_json::from_str(value).map_err(|_| Error::Validation { reason: reason.to_owned() }.into())
}

fn local_service(store: &Arc<store::SqlStore>, directory: &Path) -> Result<PreviewService, Error> {
    Ok(PreviewService::from_resources(
        Arc::clone(store),
        directory,
        resource_dir().as_deref(),
        guest_layers(store, directory)?,
        install_gateways(Arc::clone(store)),
        preview_values(),
    ))
}

fn selected_repository(
    global: &GlobalArgs,
    identity: &PreviewIdentity,
) -> Result<Option<String>, Failure> {
    identity.validate().map_err(|_| Error::Validation { reason: INVALID_IDENTITY.to_owned() })?;
    let Some((path, common)) = repository_location(global)? else {
        return Ok(None);
    };
    with_scoped_repository(&path, || git_engine::preview_source_context(&path))?;
    let actual = repository_identity_from_directory(&common)?;
    Ok((actual.as_str() == identity.repository_identity).then_some(path))
}

fn scoped_repository(path: &str) -> Result<Arc<RepositoryScope>, Failure> {
    let directory = Path::new(path);
    let identity = repository_identity_from_directory(directory)?;
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(identity, directory, GrantSource::HostConfiguration)?;
    Ok(scope)
}

fn with_scoped_repository<T>(
    path: &str,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Failure> {
    let scope = scoped_repository(path)?;
    let admission = scope.admit(Path::new(path))?;
    Ok(scope.with_valid_admission(&admission, || admission.with_binding(operation))?)
}

fn repository_location(global: &GlobalArgs) -> Result<Option<(String, PathBuf)>, Failure> {
    if global.remote.is_some() {
        return Ok(None);
    }
    let path = match &global.repo {
        Some(path) => path.clone(),
        None => {
            std::env::current_dir().map_err(|error| Error::Ipc { detail: error.to_string() })?
        }
    };
    let path = path.canonicalize().map_err(|error| Error::Ipc { detail: error.to_string() })?;
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_IDENTITY.to_owned() })?
        .to_owned();
    let identity = repository_identity_from_directory(Path::new(&path))?;
    let scope = RepositoryScope::default();
    scope.grant_repository_identity(identity, Path::new(&path), GrantSource::HostConfiguration)?;
    let admission = scope.admit(Path::new(&path))?;
    let common = admission.common().to_path_buf();
    Ok(Some((path, common)))
}

fn endpoint_text(endpoint: Option<&str>) -> &str {
    match endpoint {
        Some(endpoint) => endpoint,
        None => copy::PREVIEW_ENDPOINT_UNAVAILABLE.as_str(),
    }
}

async fn run_identity(
    global: &GlobalArgs,
    pull_request_id: &str,
    revision: &str,
) -> Result<Output, Failure> {
    let (_, common) = match location_or_unavailable(
        repository_location(global),
        IDENTITY,
        PreviewUnavailable::Repository,
    )? {
        Ok(location) => location,
        Err(output) => return Ok(output),
    };
    let directory = crate::data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&directory)?);
    let (outcome, cause) = recover_preview(
        PreviewService::peer(store).resolve_identity(&common, pull_request_id, revision).await,
        PreviewIdentityOutcome::Unavailable,
    )?;
    match outcome {
        PreviewIdentityOutcome::Identity(identity) => {
            let text = format!("{} {}\n", identity.pull_request_id, identity.revision);
            Output::new(IDENTITY, &PreviewIdentityOutcome::Identity(identity), text)
        }
        PreviewIdentityOutcome::Unavailable(reason) => {
            Ok(unavailable(IDENTITY, &PreviewIdentityOutcome::Unavailable(reason), reason)?
                .with_warning(cause))
        }
    }
}

fn preview_unavailable_reason(error: &Error) -> Option<PreviewUnavailable> {
    match error {
        Error::Store { .. }
        | Error::StoreBusy { .. }
        | Error::StoreHeldByOtherVersion { .. }
        | Error::StoreClosed
        | Error::StoreWriteConflict { .. } => Some(PreviewUnavailable::Storage),
        Error::RepositoryPathUnavailable { .. }
        | Error::RepositoryNotFound { .. }
        | Error::RepositoryNotInSession { .. } => Some(PreviewUnavailable::Repository),
        Error::LocalCheckCleanupFailed { .. } => Some(PreviewUnavailable::Workspace),
        Error::Ipc { detail } if detail == PREVIEW_LIVENESS_UNKNOWN => {
            Some(PreviewUnavailable::Workspace)
        }
        _ => None,
    }
}

fn recover_preview<T>(
    result: shared_errors::Result<T>,
    unavailable: impl FnOnce(PreviewUnavailable) -> T,
) -> Result<(T, Option<String>), Failure> {
    match result {
        Ok(outcome) => Ok((outcome, None)),
        Err(error) => match preview_unavailable_reason(&error) {
            Some(reason) => Ok((unavailable(reason), Some(error.to_string()))),
            None => Err(error.into()),
        },
    }
}

fn recover_unavailable_output(name: &'static str, error: Error) -> Result<Output, Failure> {
    match preview_unavailable_reason(&error) {
        Some(reason) => Ok(unavailable_for(name, reason)?.with_warning(Some(error.to_string()))),
        None => Err(error.into()),
    }
}

fn location_result<T>(
    result: Result<Option<T>, impl Into<Failure>>,
) -> (Option<T>, Option<String>) {
    match result {
        Ok(value) => (value, None),
        Err(error) => {
            let failure: Failure = error.into();
            (None, Some(failure.message()))
        }
    }
}

fn location_or_unavailable<T>(
    result: Result<Option<T>, impl Into<Failure>>,
    name: &'static str,
    reason: PreviewUnavailable,
) -> Result<Result<T, Output>, Failure> {
    match location_result(result) {
        (Some(value), _) => Ok(Ok(value)),
        (None, cause) => Ok(Err(unavailable_for(name, reason)?.with_warning(cause))),
    }
}

fn unavailable<T: serde::Serialize>(
    command: &'static str,
    outcome: &T,
    reason: PreviewUnavailable,
) -> Result<Output, Failure> {
    Ok(Output::new(
        command,
        outcome,
        format!(
            "{}\n",
            copy::preview_unavailable(
                crate::reply::to_value(&reason)?
                    .as_str()
                    .ok_or_else(|| Error::Ipc { detail: INVALID_UNAVAILABLE_CAUSE.to_owned() })?
            )
        ),
    )?
    .with_exit_class(ErrorClass::Unavailable))
}

fn settings_output(
    command: &'static str,
    outcome: PreviewSettingsOutcome,
) -> Result<Output, Failure> {
    match outcome {
        PreviewSettingsOutcome::Settings(settings) => {
            let text = format!(
                "{} {}\n{}",
                settings.identity.pull_request_id,
                settings.proposal.toolchain,
                recipe_text(&settings.proposal)
            );
            Output::new(command, &PreviewSettingsOutcome::Settings(settings), text)
        }
        PreviewSettingsOutcome::Unavailable(reason) => {
            unavailable(command, &PreviewSettingsOutcome::Unavailable(reason), reason)
        }
    }
}

#[derive(Serialize)]
struct ConfigurationView {
    source: PreviewConfigurationOutcome,
    settings: Option<PreviewSettings>,
}

async fn pull_request_preview(
    path: &str,
    common: &Path,
    pr: &str,
) -> Result<(Result<(PreviewService, PreviewIdentity), PreviewUnavailable>, Option<String>), Failure>
{
    let directory = crate::data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&directory)?);
    let service = local_service(&sql, &directory)?.with_repository_scope(scoped_repository(path)?);
    let id =
        RecordId::parse(pr).map_err(|_| Error::Validation { reason: INVALID_PR.to_owned() })?;
    let Some(record) = sql.find_pull_request(id).await? else {
        return Ok((Err(PreviewUnavailable::PullRequest), None));
    };
    let (identity, cause) = recover_preview(
        service.resolve_identity(common, pr, record.head_oid.as_str()).await,
        PreviewIdentityOutcome::Unavailable,
    )?;
    Ok((
        match identity {
            PreviewIdentityOutcome::Identity(identity) => Ok((service, identity)),
            PreviewIdentityOutcome::Unavailable(reason) => Err(reason),
        },
        cause,
    ))
}

async fn run_configuration_edit(
    global: &GlobalArgs,
    pr: &str,
    edit: PreviewConfigurationEdit,
) -> Result<Output, Failure> {
    let (path, common) = match location_or_unavailable(
        repository_location(global),
        CONFIG_EDIT,
        PreviewUnavailable::Repository,
    )? {
        Ok(location) => location,
        Err(output) => return Ok(output),
    };
    let (opened, cause) = pull_request_preview(&path, &common, pr).await?;
    let (service, identity) = match opened {
        Ok(opened) => opened,
        Err(reason) => return Ok(unavailable_for(CONFIG_EDIT, reason)?.with_warning(cause)),
    };
    let backend = edit.backend.clone();
    if let Some(backend) = backend.clone().filter(|_| !edit.changes_file()) {
        service.set_backend(identity.clone(), backend)?;
        let settings = service.settings_outcome(identity)?;
        return Output::new(CONFIG_EDIT, &settings, format!("{}\n", copy::PREVIEW_BACKEND_SAVED));
    }
    let outcome = match service.configuration_has_comments(&path).await? {
        Err(rejection) => PreviewConfigurationOutcome::Rejected(rejection),
        Ok(comments) => {
            if comments {
                eprintln!("{}", copy::PREVIEW_REMOVES_COMMENTS);
            }
            let outcome = service.edit_configuration(&path, identity.clone(), edit).await?;
            if let (PreviewConfigurationOutcome::Draft(_), Some(backend)) = (&outcome, backend) {
                service.set_backend(identity, backend)?;
            }
            outcome
        }
    };
    match &outcome {
        PreviewConfigurationOutcome::Draft(_) => {
            Output::new(CONFIG_EDIT, &outcome, format!("{}\n", copy::PREVIEW_CONFIG_EDITED))
        }
        PreviewConfigurationOutcome::Rejected(reason) => Ok(Output::new(
            CONFIG_EDIT,
            &outcome,
            format!("{}\n", copy::preview_config_rejected(shown(&reason.to_string()))),
        )?
        .with_exit_class(ErrorClass::InvalidInput)),
        PreviewConfigurationOutcome::Unavailable(reason) => unavailable_for(CONFIG_EDIT, *reason),
    }
}

async fn run_pr_configuration(
    global: &GlobalArgs,
    pr: &str,
    detection_only: bool,
    approval: Option<(&String, PreviewApproval)>,
    export: bool,
) -> Result<Output, Failure> {
    let name = if export {
        CONFIG_EXPORT
    } else if approval.is_some() {
        CONFIG_APPROVE
    } else if detection_only {
        CONFIG_DETECT
    } else {
        CONFIG_SHOW
    };
    let (path, common) = match location_or_unavailable(
        repository_location(global),
        name,
        PreviewUnavailable::Repository,
    )? {
        Ok(location) => location,
        Err(output) => return Ok(output),
    };
    let (opened, cause) = pull_request_preview(&path, &common, pr).await?;
    let (service, identity) = match opened {
        Ok(opened) => opened,
        Err(reason) => {
            return Ok(configuration_unavailable(name, export, reason)?.with_warning(cause));
        }
    };
    if export && let Some(settings) = service.settings(identity.clone())? {
        let outcome = service.export_configuration(&path, settings.proposal).await?;
        return Output::new(name, &outcome, format!("{}\n", texts::words(&outcome)));
    }
    if !export && let Some((expected_proposal_digest, approval)) = approval {
        service.approve(identity.clone(), expected_proposal_digest.clone(), approval)?;
        let settings = service.settings(identity)?;
        let text = format!("{}\n{}", texts::words(&settings), host_warning(settings.as_ref()));
        return Output::new(name, &settings, text);
    }
    let source = service.read_configuration(&path, &identity, detection_only).await?;
    if let PreviewConfigurationOutcome::Unavailable(reason) = source {
        return configuration_unavailable(name, export, reason);
    }
    if export {
        let outcome = match &source {
            PreviewConfigurationOutcome::Draft(draft) => {
                let settings = service.settings(identity)?;
                let proposal =
                    settings.map_or_else(|| draft.proposal.clone(), |settings| settings.proposal);
                service.export_configuration(&path, proposal).await?
            }
            PreviewConfigurationOutcome::Rejected(reason) => {
                PreviewExportOutcome::Rejected(*reason)
            }
            PreviewConfigurationOutcome::Unavailable(reason) => {
                PreviewExportOutcome::Unavailable(*reason)
            }
        };
        return Output::new(name, &outcome, format!("{}\n", texts::words(&outcome)));
    }
    let settings = service.settings(identity)?;
    let view = ConfigurationView { source, settings };
    let proposal = match (&view.settings, &view.source) {
        (Some(settings), _) => Some(&settings.proposal),
        (None, PreviewConfigurationOutcome::Draft(draft)) => Some(&draft.proposal),
        (None, _) => None,
    };
    let recipe = proposal.map_or_else(String::new, recipe_text);
    let text =
        format!("{}\n{recipe}{}", texts::words(&view.source), host_warning(view.settings.as_ref()));
    Output::new(name, &view, text)
}

fn recipe_text(proposal: &PreviewProposal) -> String {
    let lines = proposal.recipe.iter().flat_map(texts::preview::recipe);
    lines.map(|line| line + "\n").collect()
}

fn host_warning(settings: Option<&PreviewSettings>) -> String {
    settings
        .filter(|settings| settings.pending_approval() == Some(PreviewApproval::Hosts))
        .map_or_else(String::new, |settings| {
            let hosts = settings.proposal.unlisted_hosts().join(", ");
            format!("{}\n", copy::preview_hosts_not_allowed(hosts))
        })
}

fn configuration_unavailable(
    name: &'static str,
    export: bool,
    reason: PreviewUnavailable,
) -> Result<Output, Failure> {
    if export {
        unavailable(name, &PreviewExportOutcome::Unavailable(reason), reason)
    } else {
        unavailable(name, &PreviewConfigurationOutcome::Unavailable(reason), reason)
    }
}

fn session_output(
    command: &'static str,
    outcome: PreviewSessionOutcome,
    logs: bool,
) -> Result<Output, Failure> {
    match outcome {
        PreviewSessionOutcome::Session(session) => {
            let text = if logs {
                String::from_utf8_lossy(&session.logs).into_owned()
            } else {
                format!("{} {}\n", session.generation, texts::words(&session.phase))
            };
            let class = session_exit_class(&session, command == STOP);
            let output = Output::new(command, &PreviewSessionOutcome::Session(session), text)?;
            Ok(match class {
                Some(class) => output.with_exit_class(class),
                None => output,
            })
        }
        PreviewSessionOutcome::Unavailable(reason) => {
            unavailable(command, &PreviewSessionOutcome::Unavailable(reason), reason)
        }
        PreviewSessionOutcome::Absent => {
            Ok(Output::new(command, &PreviewSessionOutcome::Absent, ABSENT_TEXT.to_owned())?
                .with_exit_class(ErrorClass::Unavailable))
        }
    }
}

async fn run_deployed(global: &GlobalArgs, number: u64) -> Result<Output, Failure> {
    let target = Target::open(global).await?;
    let output = deployed_output(&target, number).await;
    Failure::settle(output, target.close().await)
}

async fn deployed_output(target: &Target, number: u64) -> Result<Output, Failure> {
    let sql = Arc::new(store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?);
    let service = crate::commands::pr::provider_service(&sql)?;
    service.restore().await?;
    let found = match linked_for_target(&sql, &service, target).await? {
        Some(linked) => {
            let repository = provider_repository(&sql, &linked).await?;
            deployed_preview(&service, &repository, number).await?
        }
        None => None,
    };
    let text = match &found {
        Some(preview) => format!("{}\n{}\n", preview.host, preview.address),
        None => format!("{}\n", copy::PREVIEW_NO_DEPLOYED),
    };
    Output::new(DEPLOYED, &found, text)
}

pub async fn run(command: PreviewCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match &command {
        PreviewCommand::Mapping => {
            return Err(Error::Validation { reason: MAPPING_ABOUT.to_owned() }.into());
        }
        PreviewCommand::Deployed { number } => return run_deployed(global, *number).await,
        PreviewCommand::Images { pr, approve, fetch } => {
            return run_images(global, pr, approve.as_deref(), *fetch).await;
        }
        PreviewCommand::Setup {
            pr,
            compose,
            dockerfiles,
            start_script,
            create,
            values_file,
            save,
        } => {
            let change = PreviewSetupChange {
                compose_file: compose.clone(),
                dockerfiles: dockerfiles.clone(),
                start_script: start_script.as_ref().map(|script| match script.as_str() {
                    NO_START_SCRIPT => String::new(),
                    _ => script.clone(),
                }),
                create_values: *create,
                values_file: values_file.clone(),
                typed_values: Vec::new(),
                release: *save,
            };
            let changes = *save
                || *create
                || compose.is_some()
                || !dockerfiles.is_empty()
                || start_script.is_some()
                || values_file.is_some();
            return run_setup(global, pr, changes.then_some(change)).await;
        }
        PreviewCommand::Export { pr } => {
            return run_pr_configuration(global, pr, false, None, true).await;
        }
        PreviewCommand::Config { command: PreviewConfigCommand::Detect { pr } } => {
            return run_pr_configuration(global, pr, true, None, false).await;
        }
        PreviewCommand::Config {
            command: PreviewConfigCommand::Approve { pr, expected_proposal_digest, hosts },
        } => {
            let approval =
                if *hosts { PreviewApproval::Hosts } else { PreviewApproval::Configuration };
            let approval = Some((expected_proposal_digest, approval));
            return run_pr_configuration(global, pr, false, approval, false).await;
        }
        PreviewCommand::Config {
            command:
                PreviewConfigCommand::Edit {
                    pr,
                    start,
                    install,
                    port,
                    env,
                    no_env,
                    backend,
                    backend_env,
                    no_backend,
                },
        } => {
            let edit = PreviewConfigurationEdit {
                install: install.clone(),
                start: start.clone(),
                port: *port,
                environment: (*no_env || !env.is_empty()).then(|| env.clone()),
                backend: match (backend, backend_env) {
                    (Some(address), Some(variable)) => Some(Some(
                        PreviewBackend::parse(address, variable)
                            .map_err(|reason| Error::Validation { reason: reason.to_string() })?,
                    )),
                    _ => no_backend.then_some(None),
                },
            };
            return run_configuration_edit(global, pr, edit).await;
        }
        PreviewCommand::Config { command: PreviewConfigCommand::Show { identity } }
            if !identity.starts_with('{') =>
        {
            return run_pr_configuration(global, identity, false, None, false).await;
        }
        _ => {}
    }
    if let PreviewCommand::Sources { revision_root, changed_paths } = &command {
        return run_sources(revision_root.clone(), changed_paths.clone(), global);
    }
    if let PreviewCommand::Compare { pull_request_id, .. } = &command {
        return run_compare(global, pull_request_id).await;
    }
    if let PreviewCommand::Route { session_id, path, other } = &command {
        return run_route(global, session_id, path, other.as_deref()).await;
    }
    if let PreviewCommand::Identity { pull_request_id, revision } = &command {
        return run_identity(global, pull_request_id, revision).await;
    }
    if let PreviewCommand::Stop { session_id, other } = &command {
        return match other {
            Some(other) => run_stop_pair(global, session_id, other).await,
            None => run_session_command(STOP, session_id, global).await,
        };
    }
    if let PreviewCommand::Logs { session_id } = &command {
        return run_session_command(LOGS, session_id, global).await;
    }
    if let PreviewCommand::Endpoint { session_id } = &command {
        return run_session_command(ENDPOINT, session_id, global).await;
    }
    let (name, identity_text) = match &command {
        PreviewCommand::Config { command } => match command {
            PreviewConfigCommand::Show { identity } => (CONFIG_SHOW, identity),
            PreviewConfigCommand::Propose { identity, .. } => (CONFIG_PROPOSE, identity),
            PreviewConfigCommand::Authorize { identity, .. } => (CONFIG_AUTHORIZE, identity),
            PreviewConfigCommand::Detect { .. }
            | PreviewConfigCommand::Approve { .. }
            | PreviewConfigCommand::Edit { .. } => {
                return unavailable_for(CONFIG_SHOW, PreviewUnavailable::Configuration);
            }
        },
        PreviewCommand::Start { identity } => (START, identity),
        PreviewCommand::Status { identity } => (STATUS, identity),
        PreviewCommand::Mapping
        | PreviewCommand::Sources { .. }
        | PreviewCommand::Identity { .. }
        | PreviewCommand::Deployed { .. }
        | PreviewCommand::Images { .. }
        | PreviewCommand::Setup { .. }
        | PreviewCommand::Stop { .. }
        | PreviewCommand::Logs { .. }
        | PreviewCommand::Endpoint { .. }
        | PreviewCommand::Compare { .. }
        | PreviewCommand::Route { .. } => {
            return unavailable_for(STATUS, PreviewUnavailable::Session);
        }
        PreviewCommand::Export { .. } => {
            return unavailable_for(CONFIG_EXPORT, PreviewUnavailable::Configuration);
        }
    };
    let identity: PreviewIdentity = parse(identity_text, INVALID_IDENTITY)?;
    let repository_path = match location_or_unavailable(
        selected_repository(global, &identity),
        name,
        PreviewUnavailable::Repository,
    )? {
        Ok(path) => path,
        Err(output) => return Ok(output),
    };
    let directory = crate::data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&directory)?);
    let service = PreviewService::peer(Arc::clone(&store));
    match command {
        PreviewCommand::Mapping => {
            Err(Error::Validation { reason: MAPPING_ABOUT.to_owned() }.into())
        }
        PreviewCommand::Config { command: PreviewConfigCommand::Show { .. } } => {
            settings_output(name, service.settings_outcome(identity)?)
        }
        PreviewCommand::Config {
            command: PreviewConfigCommand::Propose { layers, context, .. },
        } => {
            let layers: Vec<PreviewProposalLayer> = parse(&layers, INVALID_LAYERS)?;
            let context: ResolutionContext = parse(&context, INVALID_CONTEXT)?;
            let expected =
                service.settings(identity.clone())?.map(|settings| settings.proposal_sha256);
            let digest = match service.save_proposals(identity, layers, context, expected) {
                Ok(digest) => digest,
                Err(error @ Error::Validation { .. }) => return Err(error.into()),
                Err(error) => return recover_unavailable_output(name, error),
            };
            let text = format!("{}\n{digest}\n", copy::PREVIEW_PROPOSAL_SAVED);
            Output::new(name, &digest, text)
        }
        PreviewCommand::Config {
            command: PreviewConfigCommand::Authorize { authorization, .. },
        } => {
            let authorization: PreviewLocalAuthorization =
                parse(&authorization, INVALID_AUTHORIZATION)?;
            match service.authorize(identity, authorization) {
                Ok(()) => {}
                Err(error @ Error::Validation { .. }) => return Err(error.into()),
                Err(error) => return recover_unavailable_output(name, error),
            }
            Output::new(name, &(), format!("{}\n", copy::PREVIEW_AUTHORIZED))
        }
        PreviewCommand::Start { .. } => {
            let owner = local_service(&store, &directory)?
                .with_repository_scope(scoped_repository(&repository_path)?);
            let (outcome, start_cause) = recover_preview(
                owner
                    .start(StartPreviewRequest { repository_path, identity: identity.clone() })
                    .await,
                PreviewStartOutcome::Unavailable,
            )?;
            match outcome {
                PreviewStartOutcome::Session(session) => {
                    let record = match store.get_durable_preview_session(identity.clone()) {
                        Ok(Some(record)) if record.session.generation == session.generation => {
                            record
                        }
                        Ok(_) => return unavailable_for(name, PreviewUnavailable::Session),
                        Err(error) => return recover_unavailable_output(name, error),
                    };
                    let Some(session_id) = record.session_id else {
                        return unavailable_for(name, PreviewUnavailable::Session);
                    };
                    let endpoint = session.endpoint.clone();
                    let page_url = match owner.bootstrap_url(&identity, session.generation) {
                        Ok(page_url) => page_url,
                        Err(error) => {
                            owner.stop(identity, session.generation)?;
                            return recover_unavailable_output(name, error);
                        }
                    };
                    let text = format!("{session_id}\n{}\n", endpoint_text(page_url.as_deref()));
                    Output::new(
                        name,
                        &RunningEvent {
                            event: RUNNING_EVENT,
                            session_id: session_id.clone(),
                            endpoint,
                            page_url,
                            session,
                        },
                        text,
                    )
                }
                PreviewStartOutcome::Unavailable(reason) => {
                    let output =
                        unavailable(name, &PreviewStartOutcome::Unavailable(reason), reason)?;
                    Ok(output.with_warning(start_cause))
                }
            }
        }
        PreviewCommand::Status { .. } => session_output(name, service.session(identity)?, false),
        PreviewCommand::Sources { .. }
        | PreviewCommand::Identity { .. }
        | PreviewCommand::Deployed { .. }
        | PreviewCommand::Images { .. }
        | PreviewCommand::Setup { .. }
        | PreviewCommand::Stop { .. }
        | PreviewCommand::Logs { .. }
        | PreviewCommand::Endpoint { .. }
        | PreviewCommand::Compare { .. }
        | PreviewCommand::Route { .. } => unavailable_for(name, PreviewUnavailable::Session),
        PreviewCommand::Export { .. }
        | PreviewCommand::Config { command: PreviewConfigCommand::Detect { .. } }
        | PreviewCommand::Config { command: PreviewConfigCommand::Approve { .. } }
        | PreviewCommand::Config { command: PreviewConfigCommand::Edit { .. } } => {
            unavailable_for(name, PreviewUnavailable::Configuration)
        }
    }
}

async fn run_session_command(
    name: &'static str,
    session_id: &str,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    if global.remote.is_some() {
        return unavailable_for(name, PreviewUnavailable::Repository);
    }
    let directory = crate::data_dir::app_data_dir()?;
    if !store::durable_engine_path(&directory).exists()
        && let Err(output) = location_or_unavailable(
            repository_location(global),
            name,
            PreviewUnavailable::Repository,
        )?
    {
        return Ok(output);
    }
    let store = Arc::new(store::open_peer_sql_store(&directory)?);
    let record = match store.get_durable_preview_session_by_id(session_id.to_owned()) {
        Ok(Some(record)) => record,
        Ok(None) => return unavailable_for(name, PreviewUnavailable::Session),
        Err(error) => return recover_unavailable_output(name, error),
    };
    authorize_recorded_session(global, record.repository_path.as_deref())?;
    if name != STOP
        && let Err(output) = location_or_unavailable(
            selected_repository(global, &record.session.identity),
            name,
            PreviewUnavailable::Repository,
        )?
    {
        return Ok(output);
    }
    let service = PreviewService::peer(Arc::clone(&store));
    if name == STOP {
        let (outcome, stop_cause) = recover_preview(
            service.stop_by_session_id(session_id),
            PreviewSessionOutcome::Unavailable,
        )?;
        let PreviewSessionOutcome::Session(session) = &outcome else {
            return session_output(name, outcome, false)
                .map(|output| output.with_warning(stop_cause));
        };
        let retrying_cleanup = session.phase == PreviewPhase::Failed && session.cleanup_error;
        if matches!(session.phase, PreviewPhase::Stopped | PreviewPhase::Failed)
            && !retrying_cleanup
        {
            return session_output(name, outcome, false);
        }
        let deadline = tokio::time::Instant::now() + PREVIEW_STOP_TIMEOUT;
        loop {
            if tokio::time::Instant::now() >= deadline {
                return unavailable_for(name, PreviewUnavailable::GuestRuntime);
            }
            tokio::time::sleep(PREVIEW_STREAM_INTERVAL).await;
            let current = match store.get_durable_preview_session_by_id(session_id.to_owned()) {
                Ok(Some(current)) => current,
                Ok(None) => return unavailable_for(name, PreviewUnavailable::Session),
                Err(error) => return recover_unavailable_output(name, error),
            };
            if current.session.generation != session.generation {
                return unavailable_for(name, PreviewUnavailable::Session);
            }
            if current.session.phase == PreviewPhase::Stopped
                || (current.session.phase == PreviewPhase::Failed
                    && (!retrying_cleanup || !current.stop_requested))
            {
                return session_output(
                    name,
                    PreviewSessionOutcome::Session(current.session),
                    false,
                );
            }
        }
    } else if name == ENDPOINT {
        let outcome = service.session(record.session.identity)?;
        match outcome {
            PreviewSessionOutcome::Session(session)
                if matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
                    && session.connection
                        == shared_types::preview::PreviewConnection::Connected
                    && session.guest_running != Some(false) =>
            {
                match session.endpoint.clone() {
                    Some(endpoint) => Output::new(
                        name,
                        &PreviewSessionOutcome::Session(session),
                        format!("{endpoint}\n"),
                    ),
                    None => unavailable_for(name, PreviewUnavailable::GuestRuntime),
                }
            }
            PreviewSessionOutcome::Session(_) => {
                unavailable_for(name, PreviewUnavailable::GuestRuntime)
            }
            PreviewSessionOutcome::Absent => {
                session_output(name, PreviewSessionOutcome::Absent, false)
            }
            PreviewSessionOutcome::Unavailable(reason) => unavailable_for(name, reason),
        }
    } else {
        session_output(name, service.session(record.session.identity)?, true)
    }
}

fn authorize_recorded_session(
    global: &GlobalArgs,
    repository_path: Option<&str>,
) -> Result<(), Failure> {
    let selected = match &global.repo {
        Some(path) => path.clone(),
        None => {
            std::env::current_dir().map_err(|_| Error::RepositoryNotInSession { path: None })?
        }
    };
    let selected = match selected.canonicalize() {
        Ok(path) => path,
        Err(_) => selected,
    };
    if repository_path.is_some_and(|path| Path::new(path) == selected) {
        return Ok(());
    }
    Err(Error::RepositoryNotInSession { path: repository_path.map(PathBuf::from) }.into())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum PreviewManifestStatus {
    Ready,
    Unavailable,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewManifestResult {
    operation: &'static str,
    status: PreviewManifestStatus,
    source_paths: Vec<String>,
}

fn run_sources(
    revision_root: PathBuf,
    changed_paths: Vec<String>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let sources = if global.repo.is_some() || global.remote.is_some() {
        Ok(None)
    } else {
        match existing_source_paths(&revision_root, &changed_paths) {
            Ok(paths) => Ok((!paths.is_empty()).then_some(paths)),
            Err(error) => Err(error),
        }
    };
    let (status, source_paths, text, cause) = match sources {
        Ok(Some(paths)) => (PreviewManifestStatus::Ready, paths, copy::PREVIEW_SOURCE_READY, None),
        Ok(None) => {
            (PreviewManifestStatus::Unavailable, Vec::new(), copy::PREVIEW_SOURCE_UNAVAILABLE, None)
        }
        Err(error) => (
            PreviewManifestStatus::Unavailable,
            Vec::new(),
            copy::PREVIEW_SOURCE_UNAVAILABLE,
            Some(error),
        ),
    };
    Ok(Output::new(
        SOURCES_COMMAND,
        &PreviewManifestResult { operation: SOURCES_COMMAND, status, source_paths },
        text.to_owned(),
    )?
    .with_warning(cause.map(|error| error.to_string())))
}

fn unavailable_for(command: &'static str, reason: PreviewUnavailable) -> Result<Output, Failure> {
    match command {
        CONFIG_DETECT | CONFIG_APPROVE | CONFIG_EDIT => {
            configuration_unavailable(command, false, reason)
        }
        CONFIG_EXPORT => configuration_unavailable(command, true, reason),
        IMAGES => unavailable(command, &None::<PreviewImagesState>, reason),
        CONFIG_SHOW | CONFIG_PROPOSE | CONFIG_AUTHORIZE => {
            unavailable(command, &PreviewSettingsOutcome::Unavailable(reason), reason)
        }
        IDENTITY => unavailable(command, &PreviewIdentityOutcome::Unavailable(reason), reason),
        START => unavailable(command, &PreviewStartOutcome::Unavailable(reason), reason),
        COMPARE => unavailable(command, &PreviewComparisonOutcome::Unavailable(reason), reason),
        _ => unavailable(command, &PreviewSessionOutcome::Unavailable(reason), reason),
    }
}

fn value_state(state: PreviewValueState) -> texts::Text {
    match state {
        PreviewValueState::Missing => copy::PREVIEW_VALUE_MISSING,
        PreviewValueState::Created => copy::PREVIEW_VALUE_CREATED,
        PreviewValueState::Taken => copy::PREVIEW_VALUE_TAKEN,
    }
}

fn setup_text(setup: &PreviewSetup) -> String {
    let shown = |value: &Option<String>| match value {
        Some(value) => value.clone(),
        None => NOT_SET.to_owned(),
    };
    let mut lines = vec![copy::preview_setup_compose(shown(&setup.compose_file))];
    lines.extend(
        setup
            .images
            .iter()
            .map(|image| copy::preview_setup_image(&image.image, shown(&image.dockerfile))),
    );
    lines.push(copy::preview_setup_script(shown(&setup.start_script)));
    lines.extend(
        setup
            .values
            .iter()
            .map(|value| copy::preview_setup_value(&value.name, value_state(value.state))),
    );
    lines.push(copy::preview_setup_released(setup.released));
    lines.into_iter().map(|line| escaped_path(&line) + "\n").collect()
}

async fn run_setup(
    global: &GlobalArgs,
    pr: &str,
    change: Option<PreviewSetupChange>,
) -> Result<Output, Failure> {
    let (path, common) = match location_or_unavailable(
        repository_location(global),
        SETUP,
        PreviewUnavailable::Repository,
    )? {
        Ok(location) => location,
        Err(output) => return Ok(output),
    };
    let (opened, cause) = pull_request_preview(&path, &common, pr).await?;
    let (service, identity) = match opened {
        Ok(opened) => opened,
        Err(reason) => return Ok(unavailable_for(SETUP, reason)?.with_warning(cause)),
    };
    let setup = match change {
        Some(change) => service.save_setup(&path, &identity, change).await?,
        None => service.setup(&path, &identity).await?,
    };
    let text = setup_text(&setup);
    Output::new(SETUP, &setup, text)
}

async fn run_images(
    global: &GlobalArgs,
    pr: &str,
    approve: Option<&str>,
    fetch: bool,
) -> Result<Output, Failure> {
    let (path, common) = match location_or_unavailable(
        repository_location(global),
        IMAGES,
        PreviewUnavailable::Repository,
    )? {
        Ok(location) => location,
        Err(output) => return Ok(output),
    };
    let (opened, cause) = pull_request_preview(&path, &common, pr).await?;
    let (service, identity) = match opened {
        Ok(opened) => opened,
        Err(reason) => return Ok(unavailable_for(IMAGES, reason)?.with_warning(cause)),
    };
    let Some(plan) = preview_image_plan(&service, &path, identity).await? else {
        return Output::new(
            IMAGES,
            &None::<PreviewImagesState>,
            format!("{}\n", copy::PREVIEW_NO_SERVICE_IMAGES),
        );
    };
    let images = PreviewImages::public(&crate::data_dir::app_data_dir()?);
    if let Some(digest) = approve {
        images.approve(&plan, digest).await?;
    }
    let state = if fetch { images.fetch(&plan, None).await? } else { images.state(&plan).await? };
    let lines: String =
        texts::preview::images(&state).into_iter().map(|line| line + "\n").collect();
    let text = format!("{}\n{lines}", state.approval_sha256);
    Output::new(IMAGES, &Some(state), text)
}

pub fn output(outcome: PreviewMappingOutcome) -> Result<Output, Failure> {
    let text = match &outcome {
        PreviewMappingOutcome::Available(sessions) => {
            let mut text = String::new();
            for session in sessions {
                match &session.result {
                    PreviewMappingSessionResult::Available { files, .. } => {
                        for file in files {
                            let path = escaped_path(&file.path);
                            text.push_str(&format!(
                                "{}  {}  {}\n",
                                path,
                                texts::words(&file.status),
                                file.rendered_instances
                            ));
                        }
                    }
                    PreviewMappingSessionResult::Unavailable(reason) => {
                        text.push_str(&format!(
                            "{} {}\n",
                            session.identity.pull_request_id,
                            copy::preview_name_unavailable(unavailable_name(*reason))
                        ));
                    }
                }
            }
            text
        }
        PreviewMappingOutcome::Unavailable(reason) => {
            format!("{}\n", copy::preview_name_unavailable(unavailable_name(*reason)))
        }
    };
    Output::new(MAPPING_COMMAND, &outcome, text)
}

pub fn open_unavailable(
    error: Failure,
    remote: bool,
) -> Result<PreviewMappingUnavailable, Failure> {
    let reason = match (remote, &error) {
        (false, Failure::Local(local)) if local.is_repository_unavailable() => {
            PreviewMappingUnavailable::Repository
        }
        (false, Failure::Local(Error::Store { .. })) => PreviewMappingUnavailable::Initialization,
        (
            true,
            Failure::Local(Error::Authentication { .. } | Error::RepositoryNotInSession { .. }),
        ) => PreviewMappingUnavailable::RemoteAuthorization,
        (true, _)
            if error.code() == Error::RemotePeerClosed.code()
                || error.code() == Error::RemoteSessionUnavailable.code() =>
        {
            PreviewMappingUnavailable::RemoteSession
        }
        _ => return Err(error),
    };
    Ok(reason)
}

fn escaped_path(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for character in path.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn unavailable_name(reason: PreviewMappingUnavailable) -> ::texts::Text {
    match reason {
        PreviewMappingUnavailable::Repository => copy::PREVIEW_NAME_REPOSITORY,
        PreviewMappingUnavailable::Initialization => copy::PREVIEW_NAME_INITIALIZATION,
        PreviewMappingUnavailable::Worktree => copy::PREVIEW_NAME_WORKTREE,
        PreviewMappingUnavailable::StoppedPreview => copy::PREVIEW_NAME_PREVIEW,
        PreviewMappingUnavailable::Session => copy::PREVIEW_NAME_MAPPING,
        PreviewMappingUnavailable::RemoteSession => copy::PREVIEW_NAME_REMOTE_SESSION,
        PreviewMappingUnavailable::RemoteAuthorization => copy::PREVIEW_NAME_REMOTE_AUTHORIZATION,
        PreviewMappingUnavailable::Storage => copy::PREVIEW_NAME_STORAGE,
    }
}

pub async fn run_mapping(target: &Target) -> Result<Output, Failure> {
    output(target.preview_mapping().await?)
}

fn comparison_side(
    identity: PreviewIdentityOutcome,
    service: &PreviewService,
    store: &store::SqlStore,
) -> (PreviewComparisonSide, Option<String>) {
    let mut cause = None;
    let settings = match &identity {
        PreviewIdentityOutcome::Identity(identity) => {
            match service.settings_outcome(identity.clone()) {
                Ok(outcome) => Some(outcome),
                Err(error) => {
                    cause = Some(error.to_string());
                    Some(PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Storage))
                }
            }
        }
        PreviewIdentityOutcome::Unavailable(_) => None,
    };
    let (settings, configuration_sha256) = match settings {
        Some(PreviewSettingsOutcome::Settings(settings)) => match settings.proposal.digest() {
            Ok(digest) => (Some(PreviewSettingsOutcome::Settings(settings)), Some(digest)),
            Err(error) => {
                cause.get_or_insert_with(|| error.to_string());
                (Some(PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Configuration)), None)
            }
        },
        other => (other, None),
    };
    let (session, session_id) = match &identity {
        PreviewIdentityOutcome::Identity(identity) => match service.session(identity.clone()) {
            Ok(PreviewSessionOutcome::Session(session)) => {
                let session_id = match store.get_durable_preview_session(identity.clone()) {
                    Ok(Some(record)) if record.session.generation == session.generation => {
                        record.session_id
                    }
                    Ok(_) => None,
                    Err(error) => {
                        cause.get_or_insert_with(|| error.to_string());
                        return (
                            PreviewComparisonSide {
                                identity: PreviewIdentityOutcome::Identity(identity.clone()),
                                settings: settings.clone(),
                                configuration_sha256,
                                session: Some(PreviewStartOutcome::Unavailable(
                                    PreviewUnavailable::Storage,
                                )),
                                session_id: None,
                            },
                            cause,
                        );
                    }
                };
                (Some(PreviewStartOutcome::Session(session)), session_id)
            }
            Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session)) => (None, None),
            Ok(PreviewSessionOutcome::Unavailable(reason)) => {
                (Some(PreviewStartOutcome::Unavailable(reason)), None)
            }
            Ok(PreviewSessionOutcome::Absent) => (None, None),
            Err(error) => {
                cause.get_or_insert_with(|| error.to_string());
                (Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)), None)
            }
        },
        PreviewIdentityOutcome::Unavailable(_) => (None, None),
    };
    let session = if session.is_none()
        && matches!(
            &settings,
            Some(PreviewSettingsOutcome::Settings(settings))
                if settings.local_authorization.is_none()
        ) {
        Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization))
    } else {
        session
    };
    (PreviewComparisonSide { identity, settings, configuration_sha256, session, session_id }, cause)
}

fn ready_to_start(side: &PreviewComparisonSide) -> Option<PreviewIdentity> {
    match (&side.identity, &side.settings) {
        (
            PreviewIdentityOutcome::Identity(identity),
            Some(PreviewSettingsOutcome::Settings(settings)),
        ) if settings.local_authorization.is_some() => Some(identity.clone()),
        _ => None,
    }
}

fn launchable(side: &PreviewComparisonSide) -> Option<PreviewIdentity> {
    let settled = match &side.session {
        None => true,
        Some(PreviewStartOutcome::Session(session)) => {
            !session_active(session) && session.guest_running != Some(true)
        }
        Some(PreviewStartOutcome::Unavailable(_)) => false,
    };
    settled.then(|| ready_to_start(side)).flatten()
}

fn selected_side(
    comparison: &mut PreviewComparison,
    side: ComparisonSide,
) -> &mut PreviewComparisonSide {
    match side {
        ComparisonSide::Before => &mut comparison.before,
        ComparisonSide::After => &mut comparison.after,
    }
}

fn comparison_side_unavailable(side: &PreviewComparisonSide) -> bool {
    matches!(&side.identity, PreviewIdentityOutcome::Unavailable(_))
        || matches!(&side.session, Some(PreviewStartOutcome::Unavailable(_)))
        || (side.session.is_none()
            && matches!(&side.settings, Some(PreviewSettingsOutcome::Unavailable(_))))
}

pub async fn run_compare(global: &GlobalArgs, pull_request_id: &str) -> Result<Output, Failure> {
    let capacity = comparison_session_capacity()?;
    match read_comparison(global, pull_request_id, capacity).await? {
        Ok(source) => comparison_output(&source.comparison, &source.causes),
        Err((reason, cause)) => Ok(unavailable_for(COMPARE, reason)?.with_warning(cause)),
    }
}

pub async fn run_foreground_compare(
    global: &GlobalArgs,
    pull_request_id: &str,
    side: ComparisonSide,
    mut emit: impl FnMut(Output) -> Result<(), Failure>,
) -> Result<u8, Failure> {
    let capacity = comparison_session_capacity()?;
    let mut source = match read_comparison(global, pull_request_id, capacity).await? {
        Ok(source) => source,
        Err((reason, cause)) => {
            return emitted(unavailable_for(COMPARE, reason)?.with_warning(cause), &mut emit);
        }
    };
    let active = match location_or_unavailable(
        active_preview_session_count(&source.store).map(Some),
        COMPARE,
        PreviewUnavailable::Storage,
    )? {
        Ok(active) => active,
        Err(output) => return emitted(output, &mut emit),
    };
    let slots = capacity.saturating_sub(active);
    let mut launches = Vec::new();
    for selected in comparison_launch_sides(side, capacity) {
        let side = selected_side(&mut source.comparison, selected);
        match launchable(side) {
            Some(identity) if launches.len() < slots => launches.push((selected, identity)),
            Some(_) => {
                side.session = Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity));
            }
            None => {}
        }
    }
    if launches.is_empty() {
        return emitted(comparison_output(&source.comparison, &source.causes)?, &mut emit);
    }
    let service = comparison_service(&source)?;
    let mut signals = Signals::listen()?;
    let identities: Vec<_> = launches.iter().map(|(_, identity)| identity.clone()).collect();
    let start = service.start_pair(&source.repository_path, identities.clone(), capacity);
    let (started, cancelled) = start_or_cancel(&service, start, &mut signals).await;
    let (started, started_cause) = match recover_preview(started, PreviewPairStart::Refused) {
        Ok(recovered) => recovered,
        Err(failure) => return Failure::settle(Err(failure), service.stop_all().await),
    };
    source.causes.extend(started_cause);
    let followed = match started {
        PreviewPairStart::Started(sessions) => {
            if cancelled {
                service.stop_all().await?;
            }
            for (selected, _) in &launches {
                let side = selected_side(&mut source.comparison, *selected);
                let (updated, cause) =
                    comparison_side(side.identity.clone(), &service, &source.store);
                *side = updated;
                source.causes.extend(cause);
            }
            for ((selected, _), launch) in launches.iter().zip(sessions) {
                if let PreviewSessionOutcome::Unavailable(reason) = launch.session {
                    selected_side(&mut source.comparison, *selected).session =
                        Some(PreviewStartOutcome::Unavailable(reason));
                }
            }
            let live = LiveComparison { service: &service, sessions: &identities, pull_request_id };
            follow_comparison(live, source, &mut signals, &mut emit).await
        }
        PreviewPairStart::Refused(reason) => {
            for (selected, _) in &launches {
                selected_side(&mut source.comparison, *selected).session =
                    Some(PreviewStartOutcome::Unavailable(reason));
            }
            comparison_output(&source.comparison, &source.causes)
                .and_then(|output| emitted(output, &mut emit))
        }
    };
    Failure::settle(followed, service.stop_all().await)
}

struct LiveComparison<'a> {
    service: &'a PreviewService,
    sessions: &'a [PreviewIdentity],
    pull_request_id: &'a str,
}

async fn follow_comparison(
    LiveComparison { service, sessions, pull_request_id }: LiveComparison<'_>,
    source: ComparisonSource,
    signals: &mut Signals,
    emit: &mut impl FnMut(Output) -> Result<(), Failure>,
) -> Result<u8, Failure> {
    let ComparisonSource { store, common, mut comparison, causes, .. } = source;
    let code = emitted(comparison_output(&comparison, &causes)?, emit)?;
    let peer = PreviewService::peer(store);
    let mut interval = tokio::time::interval(PREVIEW_STREAM_INTERVAL);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            _ = signals.received() => {
                service.stop_every()?;
            }
        }
        if !comparison.stale {
            let current = peer.resolve_comparison(&common, pull_request_id).await?;
            if comparison_is_stale(&current, &comparison) {
                comparison.stale = true;
                emit(Output::new(
                    COMPARE,
                    &PreviewComparisonOutcome::Comparison(Box::new(comparison.clone())),
                    format!("{}\n", copy::PREVIEW_COMPARE_PREPARED),
                )?)?;
            }
        }
        let mut complete = 0;
        let mut failed = code != crate::reply::EXIT_SUCCESS;
        for identity in sessions {
            let reason = match service.session(identity.clone())? {
                PreviewSessionOutcome::Session(session) => {
                    if foreground_session_complete(&session) {
                        complete += 1;
                        failed |= session_exit_class(&session, true).is_some();
                    }
                    continue;
                }
                PreviewSessionOutcome::Unavailable(reason) => reason,
                PreviewSessionOutcome::Absent => PreviewUnavailable::Session,
            };
            return emitted(unavailable_for(COMPARE, reason)?, emit);
        }
        if complete == sessions.len() {
            return Ok(if failed {
                crate::reply::exit_code(ErrorClass::Unavailable)
            } else {
                crate::reply::EXIT_SUCCESS
            });
        }
    }
}

fn comparison_service(source: &ComparisonSource) -> Result<PreviewService, Failure> {
    let store = &source.store;
    Ok(local_service(store, &source.directory)?
        .with_repository_scope(scoped_repository(&source.repository_path)?))
}

pub fn comparison_is_stale(
    current: &PreviewComparisonIdentityOutcome,
    comparison: &PreviewComparison,
) -> bool {
    match current {
        PreviewComparisonIdentityOutcome::Comparison(pair) => {
            pair.before != comparison.before.identity || pair.after != comparison.after.identity
        }
        PreviewComparisonIdentityOutcome::Unavailable(_) => true,
    }
}

async fn read_comparison(
    global: &GlobalArgs,
    pull_request_id: &str,
    capacity: usize,
) -> Result<Result<ComparisonSource, (PreviewUnavailable, Option<String>)>, Failure> {
    let (location, cause) = location_result(repository_location(global));
    let Some((repository_path, common)) = location else {
        return Ok(Err((PreviewUnavailable::Repository, cause)));
    };
    let (scoped, cause) = location_result(
        with_scoped_repository(&repository_path, || {
            git_engine::preview_source_context(&repository_path)
        })
        .map(Some),
    );
    if scoped.is_none() {
        return Ok(Err((PreviewUnavailable::Repository, cause)));
    }
    let directory = crate::data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&directory)?);
    let peer = PreviewService::peer(Arc::clone(&store));
    let (comparison_identities, comparison_cause) = recover_preview(
        peer.resolve_comparison(&common, pull_request_id).await,
        PreviewComparisonIdentityOutcome::Unavailable,
    )?;
    let identities = match comparison_identities {
        PreviewComparisonIdentityOutcome::Comparison(identities) => identities,
        PreviewComparisonIdentityOutcome::Unavailable(reason) => {
            return Ok(Err((reason, comparison_cause)));
        }
    };
    let (before, before_cause) = comparison_side(identities.before, &peer, &store);
    let (after, after_cause) = comparison_side(identities.after, &peer, &store);
    let causes: Vec<String> = [before_cause, after_cause].into_iter().flatten().collect();
    let comparison = PreviewComparison {
        before,
        after,
        on_demand: capacity == PREVIEW_COMPARISON_ON_DEMAND_SESSIONS,
        stale: false,
    };
    Ok(Ok(ComparisonSource { repository_path, common, directory, store, comparison, causes }))
}

fn comparison_output(comparison: &PreviewComparison, causes: &[String]) -> Result<Output, Failure> {
    let unavailable = comparison_side_unavailable(&comparison.before)
        || comparison_side_unavailable(&comparison.after);
    let outcome = PreviewComparisonOutcome::Comparison(Box::new(comparison.clone()));
    let text = if unavailable {
        copy::PREVIEW_COMPARE_UNAVAILABLE
    } else {
        copy::PREVIEW_COMPARE_PREPARED
    };
    let output = Output::new(COMPARE, &outcome, format!("{text}\n"))?;
    let output = if unavailable { output.with_exit_class(ErrorClass::Unavailable) } else { output };
    Ok(if causes.is_empty() { output } else { output.with_warning(Some(causes.join("; "))) })
}

async fn probe_session_route(
    store: &Arc<store::SqlStore>,
    global: &GlobalArgs,
    session_id: &str,
    path: &str,
) -> (PreviewRouteSession, Option<String>) {
    let mut cause = None;
    let availability = match store.get_durable_preview_session_by_id(session_id.to_owned()) {
        Ok(Some(record)) => match selected_repository(global, &record.session.identity) {
            Ok(Some(_)) => {
                let session =
                    PreviewService::peer(Arc::clone(store)).session(record.session.identity);
                match session {
                    Ok(PreviewSessionOutcome::Session(session))
                        if session.generation == record.session.generation
                            && matches!(
                                session.phase,
                                PreviewPhase::Running | PreviewPhase::Ready
                            )
                            && session.connection
                                == shared_types::preview::PreviewConnection::Connected =>
                    {
                        match session.endpoint {
                            Some(endpoint) => {
                                providers::preview_route::probe_preview_route(&endpoint, path).await
                            }
                            None => PreviewRouteAvailability::Unavailable,
                        }
                    }
                    Ok(_) => PreviewRouteAvailability::Unavailable,
                    Err(error) => {
                        cause = Some(error.to_string());
                        PreviewRouteAvailability::Unavailable
                    }
                }
            }
            Ok(None) => PreviewRouteAvailability::Unavailable,
            Err(error) => {
                cause = Some(error.message());
                PreviewRouteAvailability::Unavailable
            }
        },
        Ok(None) => PreviewRouteAvailability::Unavailable,
        Err(error) => {
            cause = Some(error.to_string());
            PreviewRouteAvailability::Unavailable
        }
    };
    (PreviewRouteSession { session_id: session_id.to_owned(), availability }, cause)
}

async fn run_route(
    global: &GlobalArgs,
    session_id: &str,
    path: &str,
    other: Option<&str>,
) -> Result<Output, Failure> {
    validate_preview_route(path)
        .map_err(|_| Error::Validation { reason: INVALID_ROUTE.to_owned() })?;
    let session_ids = match other {
        Some(other) => vec![session_id, other],
        None => vec![session_id],
    };
    let directory = crate::data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&directory)?);
    for id in &session_ids {
        if let Some(record) = store.get_durable_preview_session_by_id((*id).to_owned())? {
            authorize_recorded_session(global, record.repository_path.as_deref())?;
        }
    }
    let (location, cause) = location_result(repository_location(global));
    let Some((repository_path, _)) = location else {
        return unavailable_route_output(path, &session_ids, cause);
    };
    let (_, cause) = location_result(
        with_scoped_repository(&repository_path, || {
            git_engine::preview_source_context(&repository_path)
        })
        .map(Some),
    );
    if cause.is_some() {
        return unavailable_route_output(path, &session_ids, cause);
    }
    let mut sessions = Vec::new();
    let mut causes = Vec::new();
    for id in session_ids {
        let (session, cause) = probe_session_route(&store, global, id, path).await;
        sessions.push(session);
        causes.extend(cause);
    }
    route_output(path, sessions, causes)
}

fn unavailable_route_output(
    path: &str,
    session_ids: &[&str],
    cause: Option<String>,
) -> Result<Output, Failure> {
    route_output(
        path,
        session_ids
            .iter()
            .map(|session_id| PreviewRouteSession {
                session_id: (*session_id).to_owned(),
                availability: PreviewRouteAvailability::Unavailable,
            })
            .collect(),
        cause.into_iter().collect(),
    )
}

fn route_output(
    path: &str,
    sessions: Vec<PreviewRouteSession>,
    causes: Vec<String>,
) -> Result<Output, Failure> {
    let unavailable = sessions
        .iter()
        .any(|session| session.availability == PreviewRouteAvailability::Unavailable);
    let report = PreviewRouteReport { path: path.to_owned(), sessions };
    let output = Output::new(ROUTE, &report, format!("{}\n", texts::words(&report)))?;
    let output = if unavailable { output.with_exit_class(ErrorClass::Unavailable) } else { output };
    Ok(if causes.is_empty() { output } else { output.with_warning(Some(causes.join("; "))) })
}

async fn run_stop_pair(
    global: &GlobalArgs,
    session_id: &str,
    other: &str,
) -> Result<Output, Failure> {
    let directory = crate::data_dir::app_data_dir()?;
    let store = store::open_peer_sql_store(&directory)?;
    for id in [session_id, other] {
        let record = store.get_durable_preview_session_by_id(id.to_owned())?;
        if let Some(record) = record {
            authorize_recorded_session(global, record.repository_path.as_deref())?;
        }
    }
    let mut sessions = Vec::new();
    let mut unavailable = false;
    let mut causes = Vec::new();
    for id in [session_id, other] {
        let outcome = match run_session_command(STOP, id, global).await {
            Ok(output) => {
                unavailable |= output.exit_code() != crate::reply::EXIT_SUCCESS;
                causes.extend(output.warning().map(str::to_owned));
                serde_json::from_value(output.result)
                    .map_err(|_| Error::Ipc { detail: SESSION_ID_MISSING.to_owned() })?
            }
            Err(error) => {
                unavailable = true;
                causes.push(error.message());
                PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
            }
        };
        sessions.push(PreviewTeardownSession { session_id: id.to_owned(), outcome });
    }
    let report = PreviewTeardownReport { sessions };
    let text = if unavailable {
        copy::PREVIEW_SESSIONS_UNAVAILABLE
    } else {
        copy::PREVIEW_SESSIONS_STOPPED
    };
    let output = Output::new(STOP, &report, format!("{text}\n"))?;
    let output = if unavailable { output.with_exit_class(ErrorClass::Unavailable) } else { output };
    Ok(if causes.is_empty() { output } else { output.with_warning(Some(causes.join("; "))) })
}
