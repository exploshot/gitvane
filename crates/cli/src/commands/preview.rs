use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::{Subcommand, ValueEnum};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass};
use shared_types::preview::{
    PREVIEW_DEFAULT_MEMORY_BYTES, PreviewComparison, PreviewComparisonIdentityOutcome,
    PreviewComparisonOutcome, PreviewComparisonSide, PreviewConfigurationOutcome,
    PreviewExportOutcome, PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization,
    PreviewMappingOutcome, PreviewMappingSessionResult, PreviewMappingUnavailable, PreviewPhase,
    PreviewProposalLayer, PreviewRouteAvailability, PreviewRouteReport, PreviewRouteSession,
    PreviewSession, PreviewSessionOutcome, PreviewSettings, PreviewSettingsOutcome,
    PreviewStartOutcome, PreviewTeardownReport, PreviewTeardownSession, PreviewUnavailable,
    StartPreviewRequest, validate_preview_route,
};
use shared_types::repository_configuration::ResolutionContext;
use store::RecordId;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::preview::{
    PREVIEW_LIVENESS_UNKNOWN, PreviewService, active_preview_session_count, cleanup_pending,
};
use workspace_runtime::preview_adapter::PreviewAdapterState;
use workspace_runtime::preview_guest_layers::PreviewGuestLayers;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

use crate::GlobalArgs;
use crate::reply::{Failure, Output};
use crate::target::Target;

const SOURCES_COMMAND: &str = "preview.sources";
const MAPPING_COMMAND: &str = "preview.mapping";
const MAPPING_ABOUT: &str = "Show changed file source to rendered mapping";
const SOURCES_ABOUT: &str = "Inspect changed source files in a preview revision";
const ROOT_HELP: &str = "Directory containing the immutable preview revision";
const PATH_HELP: &str = "Changed file relative to the preview revision";
const READY_TEXT: &str = "preview source manifest ready";
const UNAVAILABLE_TEXT: &str = "preview source manifest unavailable";
const ABSENT_TEXT: &str = "absent\n";
const CONFIG_SHOW: &str = "preview.config.show";
const CONFIG_PROPOSE: &str = "preview.config.propose";
const CONFIG_AUTHORIZE: &str = "preview.config.authorize";
const CONFIG_DETECT: &str = "preview.config.detect";
const CONFIG_APPROVE: &str = "preview.config.approve";
const CONFIG_EXPORT: &str = "preview.export";
const EXPORT_ABOUT: &str = "Export review preview configuration into this repository";
const INVALID_PR: &str = "pull request id is invalid";
const IDENTITY: &str = "preview.identity";
const START: &str = "preview.start";
const STATUS: &str = "preview.status";
const STOP: &str = "preview.stop";
const LOGS: &str = "preview.logs";
const ENDPOINT: &str = "preview.endpoint";
const COMPARE: &str = "preview.compare";
const ROUTE: &str = "preview.route";
const INVALID_ROUTE: &str = "invalid preview route";
const PREVIEW_COMPARISON_CONCURRENT_SESSIONS: usize = 2;
const PREVIEW_COMPARISON_ON_DEMAND_SESSIONS: usize = 1;
const PREVIEW_COMPARISON_MEMORY_FRACTION_DIVISOR: u64 = 4;
#[cfg(target_os = "linux")]
const PREVIEW_MEMORY_KIB_BYTES: u64 = 1024;
#[cfg(target_os = "linux")]
const LINUX_AVAILABLE_MEMORY_LABEL: &str = "MemAvailable:";
#[cfg(target_os = "linux")]
const LINUX_MEMORY_INFORMATION: &str = "/proc/meminfo";
const COMPARE_PREPARED: &str = "preview comparison prepared\n";
const COMPARE_UNAVAILABLE: &str = "preview comparison unavailable\n";
const COMPARE_TEARDOWN_FAILED: &str = "preview comparison teardown failed";
const STOP_PAIR_COMPLETED: &str = "preview sessions stopped\n";
const STOP_PAIR_UNAVAILABLE: &str = "preview sessions unavailable\n";
const INVALID_UNAVAILABLE_CAUSE: &str = "preview unavailable cause must be a string";
const INVALID_IDENTITY: &str = "identity must be a PreviewIdentity JSON object";
const INVALID_LAYERS: &str = "layers must be a PreviewProposalLayer JSON array";
const INVALID_CONTEXT: &str = "context must be a ResolutionContext JSON object";
const INVALID_AUTHORIZATION: &str = "authorization must be a PreviewLocalAuthorization JSON object";
const SAVED: &str = "preview proposal saved\n";
const AUTHORIZED: &str = "preview configuration authorized\n";
const PREVIEW_RESOURCE_DIR_ENV: &str = "GITVANE_PREVIEW_RESOURCE_DIR";
const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
const MACOS_BUNDLE_RESOURCES: &str = "../Resources";
const LINUX_BUNDLE_RESOURCES: &str = "../lib/GitVane";
const RUNNING_EVENT: &str = "running";
const LOG_EVENT: &str = "log";
const SESSION_ID_MISSING: &str = "preview VM session id is unavailable";
const LOG_POSITION_UNAVAILABLE: &str = "preview log position is unavailable";
const SIGNAL_UNAVAILABLE: &str = "preview signal handler is unavailable";
const ENDPOINT_UNAVAILABLE: &str = "endpoint unavailable";
const PREVIEW_STREAM_INTERVAL: Duration = Duration::from_secs(1);
const PREVIEW_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const EXIT_INTERRUPTED: i32 = 130;
const EXIT_TERMINATED: i32 = 143;

struct LiveComparison {
    service: Arc<PreviewService>,
    guard: ComparisonSessionGuard,
    store: Arc<store::SqlStore>,
    common: PathBuf,
    pull_request_id: String,
    comparison: PreviewComparison,
    sessions: Vec<OwnedComparisonSession>,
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

pub struct ComparisonSessionGuard {
    sessions: Vec<(PreviewIdentity, u64)>,
    stop: Box<dyn FnMut(PreviewIdentity, u64) -> Result<PreviewSessionOutcome, Error>>,
}

impl ComparisonSessionGuard {
    pub fn new(
        stop: impl FnMut(PreviewIdentity, u64) -> Result<PreviewSessionOutcome, Error> + 'static,
    ) -> Self {
        Self { sessions: Vec::new(), stop: Box::new(stop) }
    }

    pub fn track(&mut self, identity: PreviewIdentity, generation: u64) {
        self.sessions.push((identity, generation));
    }

    fn cleanup(&mut self) -> Result<(), Error> {
        let mut failures = Vec::new();
        for (identity, generation) in self.sessions.drain(..) {
            match (self.stop)(identity, generation) {
                Ok(PreviewSessionOutcome::Session(_)) => {}
                Ok(PreviewSessionOutcome::Unavailable(reason)) => {
                    failures.push(format!("{reason:?}"));
                }
                Ok(PreviewSessionOutcome::Absent) => failures.push("absent".to_owned()),
                Err(error) => failures.push(error.to_string()),
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(Error::Ipc {
                detail: format!("{COMPARE_TEARDOWN_FAILED}: {}", failures.join("; ")),
            })
        }
    }

    fn disarm(&mut self) {
        self.sessions.clear();
    }
}

impl Drop for ComparisonSessionGuard {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!("{error}");
        }
    }
}

pub struct OwnedComparisonSession {
    pub identity: PreviewIdentity,
    pub session_id: String,
}

pub fn stop_owned_comparison_sessions(
    sessions: &[OwnedComparisonSession],
    mut stop: impl FnMut(&str) -> Result<PreviewSessionOutcome, Error>,
) -> Result<(), Error> {
    let mut failures = Vec::new();
    for session in sessions {
        match stop(&session.session_id) {
            Ok(PreviewSessionOutcome::Session(_)) => {}
            Ok(PreviewSessionOutcome::Unavailable(reason)) => {
                failures.push(format!("{}: {reason:?}", session.session_id));
            }
            Ok(PreviewSessionOutcome::Absent) => {
                failures.push(format!("{}: absent", session.session_id));
            }
            Err(error) => failures.push(format!("{}: {error}", session.session_id)),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::Ipc { detail: format!("{COMPARE_TEARDOWN_FAILED}: {}", failures.join("; ")) })
    }
}

fn comparison_session_capacity() -> Result<usize, Error> {
    #[cfg(target_os = "macos")]
    let memory = Some(agents::microvm::host::memory_bytes()?);
    #[cfg(not(target_os = "macos"))]
    let memory = available_preview_memory_bytes();
    Ok(comparison_capacity_for_memory(memory))
}

pub fn comparison_capacity_for_memory(memory: Option<u64>) -> usize {
    let required = PREVIEW_DEFAULT_MEMORY_BYTES
        .saturating_mul(PREVIEW_COMPARISON_CONCURRENT_SESSIONS as u64)
        .saturating_mul(PREVIEW_COMPARISON_MEMORY_FRACTION_DIVISOR);
    if memory.is_some_and(|bytes| bytes >= required) {
        PREVIEW_COMPARISON_CONCURRENT_SESSIONS
    } else {
        PREVIEW_COMPARISON_ON_DEMAND_SESSIONS
    }
}

#[cfg(target_os = "linux")]
fn available_preview_memory_bytes() -> Option<u64> {
    std::fs::read_to_string(LINUX_MEMORY_INFORMATION)
        .ok()?
        .lines()
        .find_map(|line| {
            let amount = line.strip_prefix(LINUX_AVAILABLE_MEMORY_LABEL)?;
            amount.split_whitespace().next()?.parse::<u64>().ok()
        })?
        .checked_mul(PREVIEW_MEMORY_KIB_BYTES)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn available_preview_memory_bytes() -> Option<u64> {
    None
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
    let executable = std::env::current_exe().ok()?;
    let directory = executable.parent()?;
    [
        directory.to_path_buf(),
        directory.join(MACOS_BUNDLE_RESOURCES),
        directory.join(LINUX_BUNDLE_RESOURCES),
    ]
    .into_iter()
    .find(|path| path.join(GUEST_MANIFEST_PATH).is_file())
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
        Err(output) => {
            let code = output.exit_code();
            emit(output)?;
            return Ok(code);
        }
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
        let output = unavailable_for(START, reason)?;
        let code = output.exit_code();
        emit(output)?;
        return Ok(code);
    }
    let Some(resource_dir) = resource_dir() else {
        let output = unavailable_for(START, PreviewUnavailable::Sidecars)?;
        let code = output.exit_code();
        emit(output)?;
        return Ok(code);
    };
    let (mut interrupt, mut terminate) = preview_signals()?;
    let service = PreviewService::from_resources(
        Arc::clone(&store),
        &directory,
        Some(&resource_dir),
        guest_layers(&store, &directory)?,
    )
    .with_repository_scope(scoped_repository(&repository_path)?);
    let mut cancelled = false;
    let mut start_cause: Option<String> = None;
    let outcome = {
        let request = StartPreviewRequest { repository_path, identity: identity.clone() };
        let mut start = std::pin::pin!(service.start(request));
        loop {
            let exit_status = tokio::select! {
                outcome = &mut start => {
                    let (started, recovered) =
                        recover_preview(outcome, PreviewStartOutcome::Unavailable)?;
                    start_cause = recovered;
                    break started;
                }
                _ = interrupt.recv() => EXIT_INTERRUPTED,
                _ = terminate.recv() => EXIT_TERMINATED,
            };
            match service.cancel_start(identity.clone()) {
                Ok(true) => {}
                Ok(false) => std::process::exit(exit_status),
                Err(error) => eprintln!("{error}"),
            }
            cancelled = true;
        }
    };
    if cancelled {
        if let PreviewStartOutcome::Session(session) = &outcome {
            service.stop(identity.clone(), session.generation)?;
        }
        let output = session_output(START, service.session(identity)?, false)?;
        let code = output.exit_code();
        emit(output)?;
        return Ok(code);
    }
    let session = match outcome {
        PreviewStartOutcome::Session(session) => session,
        PreviewStartOutcome::Unavailable(reason) => {
            let output = unavailable(START, &PreviewStartOutcome::Unavailable(reason), reason)?
                .with_warning(start_cause);
            let code = output.exit_code();
            emit(output)?;
            return Ok(code);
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
    let text = format!("{session_id}\n{}\n", endpoint_text(endpoint.as_deref()));
    emit(Output::new(
        START,
        &RunningEvent { event: RUNNING_EVENT, session_id: session_id.clone(), endpoint, session },
        text,
    )?)?;
    let mut seen = 0_u64;
    let mut interval = tokio::time::interval(PREVIEW_STREAM_INTERVAL);
    loop {
        let mut stop_cause: Option<String> = None;
        let outcome = tokio::select! {
            _ = interval.tick() => service.session(identity.clone())?,
            _ = interrupt.recv() => {
                let (outcome, recovered) = recover_preview(
                    service.stop(identity.clone(), generation),
                    PreviewSessionOutcome::Unavailable,
                )?;
                stop_cause = recovered;
                outcome
            }
            _ = terminate.recv() => {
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
            PreviewSessionOutcome::Absent => {
                let output = session_output(START, PreviewSessionOutcome::Absent, false)?;
                let code = output.exit_code();
                emit(output)?;
                return Ok(code);
            }
            PreviewSessionOutcome::Unavailable(reason) => {
                let output =
                    unavailable(START, &PreviewSessionOutcome::Unavailable(reason), reason)?
                        .with_warning(stop_cause);
                let code = output.exit_code();
                emit(output)?;
                return Ok(code);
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

fn parse<T: DeserializeOwned>(value: &str, reason: &'static str) -> Result<T, Failure> {
    serde_json::from_str(value).map_err(|_| Error::Validation { reason: reason.to_owned() }.into())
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
        None => ENDPOINT_UNAVAILABLE,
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
            "unavailable ({})\n",
            crate::reply::to_value(&reason)?
                .as_str()
                .ok_or_else(|| Error::Ipc { detail: INVALID_UNAVAILABLE_CAUSE.to_owned() })?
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
            let text =
                format!("{} {}\n", settings.identity.pull_request_id, settings.proposal.toolchain);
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

async fn run_pr_configuration(
    global: &GlobalArgs,
    pr: &str,
    detection_only: bool,
    expected_proposal_digest: Option<&String>,
    export: bool,
) -> Result<Output, Failure> {
    let name = if export {
        CONFIG_EXPORT
    } else if expected_proposal_digest.is_some() {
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
    let directory = crate::data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&directory)?);
    let service = PreviewService::from_resources(
        Arc::clone(&sql),
        &directory,
        resource_dir().as_deref(),
        guest_layers(&sql, &directory)?,
    )
    .with_repository_scope(scoped_repository(&path)?);
    let id =
        RecordId::parse(pr).map_err(|_| Error::Validation { reason: INVALID_PR.to_owned() })?;
    let record = sql.find_pull_request(id).await?;
    let Some(record) = record else {
        return configuration_unavailable(name, export, PreviewUnavailable::PullRequest);
    };
    let (identity, cause) = recover_preview(
        service.resolve_identity(&common, pr, record.head_oid.as_str()).await,
        PreviewIdentityOutcome::Unavailable,
    )?;
    let PreviewIdentityOutcome::Identity(identity) = identity else {
        let PreviewIdentityOutcome::Unavailable(reason) = identity else {
            return Err(Error::Validation { reason: INVALID_PR.to_owned() }.into());
        };
        return Ok(configuration_unavailable(name, export, reason)?.with_warning(cause));
    };
    if export && let Some(settings) = service.settings(identity.clone())? {
        let outcome = with_scoped_repository(&path, || {
            Ok(workspace_runtime::preview_configuration::write_preview_configuration(
                &path,
                &settings.proposal,
            ))
        })?;
        return Output::new(name, &outcome, format!("{outcome:?}\n"));
    }
    if !export && let Some(expected_proposal_digest) = expected_proposal_digest {
        service.approve(identity.clone(), expected_proposal_digest.clone())?;
        let settings = service.settings(identity)?;
        return Output::new(name, &settings, format!("{settings:?}\n"));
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
                    settings.as_ref().map_or(&draft.proposal, |settings| &settings.proposal);
                with_scoped_repository(&path, || {
                    Ok(workspace_runtime::preview_configuration::write_preview_configuration(
                        &path, proposal,
                    ))
                })?
            }
            PreviewConfigurationOutcome::Rejected(reason) => {
                PreviewExportOutcome::Rejected(*reason)
            }
            PreviewConfigurationOutcome::Unavailable(reason) => {
                PreviewExportOutcome::Unavailable(*reason)
            }
        };
        return Output::new(name, &outcome, format!("{outcome:?}\n"));
    }
    let settings = service.settings(identity)?;
    let view = ConfigurationView { source, settings };
    Output::new(name, &view, format!("{:?}\n", view.source))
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
                format!("{} {:?}\n", session.generation, session.phase)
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

pub async fn run(command: PreviewCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match &command {
        PreviewCommand::Mapping => {
            return Err(Error::Validation { reason: MAPPING_ABOUT.to_owned() }.into());
        }
        PreviewCommand::Export { pr } => {
            return run_pr_configuration(global, pr, false, None, true).await;
        }
        PreviewCommand::Config { command: PreviewConfigCommand::Detect { pr } } => {
            return run_pr_configuration(global, pr, true, None, false).await;
        }
        PreviewCommand::Config {
            command: PreviewConfigCommand::Approve { pr, expected_proposal_digest },
        } => {
            return run_pr_configuration(global, pr, false, Some(expected_proposal_digest), false)
                .await;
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
    if let PreviewCommand::Compare { pull_request_id, side } = &command {
        return run_compare(global, pull_request_id, *side).await;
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
            PreviewConfigCommand::Detect { .. } | PreviewConfigCommand::Approve { .. } => {
                return unavailable_for(CONFIG_SHOW, PreviewUnavailable::Configuration);
            }
        },
        PreviewCommand::Start { identity } => (START, identity),
        PreviewCommand::Status { identity } => (STATUS, identity),
        PreviewCommand::Mapping
        | PreviewCommand::Sources { .. }
        | PreviewCommand::Identity { .. }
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
            match service.save_proposals(identity, layers, context, expected) {
                Ok(_) => {}
                Err(error @ Error::Validation { .. }) => return Err(error.into()),
                Err(error) => return recover_unavailable_output(name, error),
            }
            Output::new(name, &(), SAVED.to_owned())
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
            Output::new(name, &(), AUTHORIZED.to_owned())
        }
        PreviewCommand::Start { .. } => {
            let resource_dir = resource_dir();
            let owner = PreviewService::from_resources(
                Arc::clone(&store),
                &directory,
                resource_dir.as_deref(),
                guest_layers(&store, &directory)?,
            )
            .with_repository_scope(scoped_repository(&repository_path)?);
            let (outcome, start_cause) = recover_preview(
                owner
                    .start(StartPreviewRequest { repository_path, identity: identity.clone() })
                    .await,
                PreviewStartOutcome::Unavailable,
            )?;
            match outcome {
                PreviewStartOutcome::Session(session) => {
                    let record = match store.get_durable_preview_session(identity) {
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
                    let text = format!("{session_id}\n{}\n", endpoint_text(endpoint.as_deref()));
                    Output::new(
                        name,
                        &RunningEvent {
                            event: RUNNING_EVENT,
                            session_id: session_id.clone(),
                            endpoint,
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
        | PreviewCommand::Stop { .. }
        | PreviewCommand::Logs { .. }
        | PreviewCommand::Endpoint { .. }
        | PreviewCommand::Compare { .. }
        | PreviewCommand::Route { .. } => unavailable_for(name, PreviewUnavailable::Session),
        PreviewCommand::Export { .. }
        | PreviewCommand::Config { command: PreviewConfigCommand::Detect { .. } }
        | PreviewCommand::Config { command: PreviewConfigCommand::Approve { .. } } => {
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
        let mut state = PreviewAdapterState::new(revision_root);
        match state.source_paths(&changed_paths) {
            Ok((paths, _)) => Ok((!paths.is_empty()).then_some(paths)),
            Err(error) => Err(error),
        }
    };
    let (status, source_paths, text, cause) = match sources {
        Ok(Some(paths)) => (PreviewManifestStatus::Ready, paths, READY_TEXT, None),
        Ok(None) => (PreviewManifestStatus::Unavailable, Vec::new(), UNAVAILABLE_TEXT, None),
        Err(error) => {
            (PreviewManifestStatus::Unavailable, Vec::new(), UNAVAILABLE_TEXT, Some(error))
        }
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
        CONFIG_DETECT | CONFIG_APPROVE => configuration_unavailable(command, false, reason),
        CONFIG_EXPORT => configuration_unavailable(command, true, reason),
        CONFIG_SHOW | CONFIG_PROPOSE | CONFIG_AUTHORIZE => {
            unavailable(command, &PreviewSettingsOutcome::Unavailable(reason), reason)
        }
        IDENTITY => unavailable(command, &PreviewIdentityOutcome::Unavailable(reason), reason),
        START => unavailable(command, &PreviewStartOutcome::Unavailable(reason), reason),
        COMPARE => unavailable(command, &PreviewComparisonOutcome::Unavailable(reason), reason),
        _ => unavailable(command, &PreviewSessionOutcome::Unavailable(reason), reason),
    }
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
                                "{}  {:?}  {}\n",
                                path, file.status, file.rendered_instances
                            ));
                        }
                    }
                    PreviewMappingSessionResult::Unavailable(reason) => {
                        text.push_str(&format!(
                            "{} {} unavailable\n",
                            session.identity.pull_request_id,
                            unavailable_name(*reason)
                        ));
                    }
                }
            }
            text
        }
        PreviewMappingOutcome::Unavailable(reason) => {
            format!("{} unavailable\n", unavailable_name(*reason))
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

fn unavailable_name(reason: PreviewMappingUnavailable) -> &'static str {
    match reason {
        PreviewMappingUnavailable::Repository => "repository",
        PreviewMappingUnavailable::Initialization => "preview initialization",
        PreviewMappingUnavailable::Worktree => "worktree",
        PreviewMappingUnavailable::StoppedPreview => "preview",
        PreviewMappingUnavailable::Session => "preview mapping",
        PreviewMappingUnavailable::RemoteSession => "remote session",
        PreviewMappingUnavailable::RemoteAuthorization => "remote authorization",
        PreviewMappingUnavailable::Storage => "storage",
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

fn active_comparison_session(side: &PreviewComparisonSide) -> bool {
    matches!(
        &side.session,
        Some(PreviewStartOutcome::Session(session))
            if matches!(session.phase, PreviewPhase::Starting | PreviewPhase::Running | PreviewPhase::Ready | PreviewPhase::Stopping)
                || session.guest_running == Some(true)
    )
}

fn comparison_side_unavailable(side: &PreviewComparisonSide) -> bool {
    matches!(&side.identity, PreviewIdentityOutcome::Unavailable(_))
        || matches!(&side.session, Some(PreviewStartOutcome::Unavailable(_)))
        || (side.session.is_none()
            && matches!(&side.settings, Some(PreviewSettingsOutcome::Unavailable(_))))
}

pub async fn run_compare(
    global: &GlobalArgs,
    pull_request_id: &str,
    side: ComparisonSide,
) -> Result<Output, Failure> {
    let (output, _) =
        prepare_comparison(global, pull_request_id, side, false, comparison_session_capacity()?)
            .await?;
    Ok(output)
}

pub async fn run_foreground_compare(
    global: &GlobalArgs,
    pull_request_id: &str,
    side: ComparisonSide,
    mut emit: impl FnMut(Output) -> Result<(), Failure>,
) -> Result<u8, Failure> {
    let (output, live) =
        prepare_comparison(global, pull_request_id, side, true, comparison_session_capacity()?)
            .await?;
    let code = output.exit_code();
    emit(output)?;
    let Some(mut live) = live else {
        return Ok(code);
    };
    let (mut interrupt, mut terminate) = preview_signals()?;
    let mut interval = tokio::time::interval(PREVIEW_STREAM_INTERVAL);
    loop {
        let stop_requested = tokio::select! {
            _ = interval.tick() => false,
            _ = interrupt.recv() => true,
            _ = terminate.recv() => true,
        };
        if stop_requested {
            stop_owned_comparison_sessions(&live.sessions, |session_id| {
                live.service.stop_by_session_id(session_id)
            })?;
        }
        if !live.comparison.stale {
            let current = PreviewService::peer(Arc::clone(&live.store))
                .resolve_comparison(&live.common, &live.pull_request_id)
                .await?;
            if comparison_is_stale(&current, &live.comparison) {
                live.comparison.stale = true;
                emit(Output::new(
                    COMPARE,
                    &PreviewComparisonOutcome::Comparison(Box::new(live.comparison.clone())),
                    COMPARE_PREPARED.to_owned(),
                )?)?;
            }
        }
        let mut complete = 0;
        let mut failed = false;
        for owned in &live.sessions {
            match live.service.session(owned.identity.clone())? {
                PreviewSessionOutcome::Session(session)
                    if foreground_session_complete(&session) =>
                {
                    complete += 1;
                    failed |= session_exit_class(&session, true).is_some();
                }
                PreviewSessionOutcome::Unavailable(reason) => {
                    stop_owned_comparison_sessions(&live.sessions, |session_id| {
                        live.service.stop_by_session_id(session_id)
                    })?;
                    let output = unavailable_for(COMPARE, reason)?;
                    let code = output.exit_code();
                    emit(output)?;
                    return Ok(code);
                }
                PreviewSessionOutcome::Absent => {
                    stop_owned_comparison_sessions(&live.sessions, |session_id| {
                        live.service.stop_by_session_id(session_id)
                    })?;
                    let output = unavailable_for(COMPARE, PreviewUnavailable::Session)?;
                    let code = output.exit_code();
                    emit(output)?;
                    return Ok(code);
                }
                _ => {}
            }
        }
        if complete == live.sessions.len() {
            live.guard.disarm();
            return Ok(if failed || code != crate::reply::EXIT_SUCCESS {
                crate::reply::exit_code(ErrorClass::Unavailable)
            } else {
                crate::reply::EXIT_SUCCESS
            });
        }
    }
}

pub fn preview_signals() -> Result<(tokio::signal::unix::Signal, tokio::signal::unix::Signal), Error>
{
    let interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|_| Error::Ipc { detail: SIGNAL_UNAVAILABLE.to_owned() })?;
    let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| Error::Ipc { detail: SIGNAL_UNAVAILABLE.to_owned() })?;
    Ok((interrupt, terminate))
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

async fn prepare_comparison(
    global: &GlobalArgs,
    pull_request_id: &str,
    side: ComparisonSide,
    launch: bool,
    capacity: usize,
) -> Result<(Output, Option<LiveComparison>), Failure> {
    let (repository_path, common) = match location_or_unavailable(
        repository_location(global),
        COMPARE,
        PreviewUnavailable::Repository,
    )? {
        Ok(location) => location,
        Err(output) => return Ok((output, None)),
    };
    if let Err(output) = location_or_unavailable(
        with_scoped_repository(&repository_path, || {
            git_engine::preview_source_context(&repository_path)
        })
        .map(Some),
        COMPARE,
        PreviewUnavailable::Repository,
    )? {
        return Ok((output, None));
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
            return Ok((unavailable_for(COMPARE, reason)?.with_warning(comparison_cause), None));
        }
    };
    let (before, before_cause) = comparison_side(identities.before, &peer, &store);
    let (after, after_cause) = comparison_side(identities.after, &peer, &store);
    let mut causes: Vec<String> = [before_cause, after_cause].into_iter().flatten().collect();
    let mut comparison = PreviewComparison {
        before,
        after,
        on_demand: capacity == PREVIEW_COMPARISON_ON_DEMAND_SESSIONS,
        stale: false,
    };
    if launch && comparison.on_demand {
        let (requested, other) = match side {
            ComparisonSide::Before => (&mut comparison.before, &mut comparison.after),
            ComparisonSide::After => (&mut comparison.after, &mut comparison.before),
        };
        if ready_to_start(requested).is_some()
            && !active_comparison_session(requested)
            && active_comparison_session(other)
        {
            requested.session =
                Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity));
            return comparison_output(comparison, None, causes);
        }
    }
    let active_count = match location_or_unavailable(
        active_preview_session_count(&store).map(Some),
        COMPARE,
        PreviewUnavailable::Storage,
    )? {
        Ok(count) => count,
        Err(output) => return Ok((output, None)),
    };
    let available_slots = capacity.saturating_sub(active_count);
    let mut live = if launch && available_slots > 0 {
        let resource_dir = resource_dir();
        let service = Arc::new(
            PreviewService::from_resources(
                Arc::clone(&store),
                &directory,
                resource_dir.as_deref(),
                guest_layers(&store, &directory)?,
            )
            .with_repository_scope(scoped_repository(&repository_path)?),
        );
        let guard_service = Arc::clone(&service);
        Some(LiveComparison {
            service,
            guard: ComparisonSessionGuard::new(move |identity, generation| {
                guard_service.stop(identity, generation)
            }),
            store: Arc::clone(&store),
            common: common.clone(),
            pull_request_id: pull_request_id.to_owned(),
            comparison: comparison.clone(),
            sessions: Vec::new(),
        })
    } else {
        None
    };
    for selected in comparison_launch_sides(side, capacity) {
        let side = match selected {
            ComparisonSide::Before => &mut comparison.before,
            ComparisonSide::After => &mut comparison.after,
        };
        if live.as_ref().is_some_and(|live| live.sessions.len() >= available_slots)
            || side.session.is_some()
        {
            if launch && side.session.is_none() && ready_to_start(side).is_some() {
                side.session = Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity));
            }
            continue;
        }
        let Some(identity) = ready_to_start(side) else {
            continue;
        };
        let Some(live) = &mut live else {
            if launch && available_slots == 0 && ready_to_start(side).is_some() {
                side.session = Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity));
            }
            continue;
        };
        let (started, started_cause) = recover_preview(
            live.service
                .start_with_capacity(
                    StartPreviewRequest {
                        repository_path: repository_path.clone(),
                        identity: identity.clone(),
                    },
                    capacity,
                )
                .await,
            PreviewStartOutcome::Unavailable,
        )?;
        causes.extend(started_cause);
        if let PreviewStartOutcome::Session(session) = &started {
            live.guard.track(session.identity.clone(), session.generation);
            match store.get_durable_preview_session(identity) {
                Ok(Some(record)) if record.session.generation == session.generation => {
                    side.session_id = record.session_id;
                }
                Ok(_) => {
                    side.session =
                        Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session))
                }
                Err(error) => match preview_unavailable_reason(&error) {
                    Some(reason) => {
                        causes.push(error.to_string());
                        side.session = Some(PreviewStartOutcome::Unavailable(reason));
                    }
                    None => return Err(error.into()),
                },
            }
            if let Some(session_id) = &side.session_id {
                live.sessions.push(OwnedComparisonSession {
                    identity: session.identity.clone(),
                    session_id: session_id.clone(),
                });
            } else {
                live.service.stop(session.identity.clone(), session.generation)?;
            }
        }
        if side.session.is_none() {
            side.session = Some(started);
        }
    }
    if let Some(owner) = &mut live {
        owner.comparison = comparison.clone();
    }
    if live.as_ref().is_some_and(|owner| owner.sessions.is_empty()) {
        live = None;
    }
    comparison_output(comparison, live, causes)
}

fn comparison_output(
    comparison: PreviewComparison,
    live: Option<LiveComparison>,
    causes: Vec<String>,
) -> Result<(Output, Option<LiveComparison>), Failure> {
    let unavailable = comparison_side_unavailable(&comparison.before)
        || comparison_side_unavailable(&comparison.after);
    let outcome = PreviewComparisonOutcome::Comparison(Box::new(comparison));
    let text = if unavailable { COMPARE_UNAVAILABLE } else { COMPARE_PREPARED };
    let output = Output::new(COMPARE, &outcome, text.to_owned())?;
    let output = if unavailable { output.with_exit_class(ErrorClass::Unavailable) } else { output };
    let output =
        if causes.is_empty() { output } else { output.with_warning(Some(causes.join("; "))) };
    Ok((output, live))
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
    let output = Output::new(ROUTE, &report, format!("{report:?}\n"))?;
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
    let text = if unavailable { STOP_PAIR_UNAVAILABLE } else { STOP_PAIR_COMPLETED };
    let output = Output::new(STOP, &report, text.to_owned())?;
    let output = if unavailable { output.with_exit_class(ErrorClass::Unavailable) } else { output };
    Ok(if causes.is_empty() { output } else { output.with_warning(Some(causes.join("; "))) })
}
