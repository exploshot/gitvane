use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::Subcommand;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass};
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    PreviewConfigurationOutcome, PreviewExportOutcome, PreviewIdentity, PreviewIdentityOutcome,
    PreviewLocalAuthorization, PreviewMappingOutcome, PreviewMappingSessionResult,
    PreviewMappingUnavailable, PreviewPhase, PreviewProposalLayer, PreviewSession,
    PreviewSessionOutcome, PreviewSettings, PreviewSettingsOutcome, PreviewStartOutcome,
    PreviewUnavailable, StartPreviewRequest,
};
use shared_types::repository_configuration::ResolutionContext;
use store::RecordId;
use workspace_runtime::preview::{PreviewService, cleanup_pending};
use workspace_runtime::preview_adapter::PreviewAdapterState;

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
const INVALID_IDENTITY: &str = "identity must be a PreviewIdentity JSON object";
const INVALID_LAYERS: &str = "layers must be a PreviewProposalLayer JSON array";
const INVALID_CONTEXT: &str = "context must be a ResolutionContext JSON object";
const INVALID_AUTHORIZATION: &str = "authorization must be a PreviewLocalAuthorization JSON object";
const SAVED: &str = "preview proposal saved\n";
const AUTHORIZED: &str = "preview configuration authorized\n";
const PREVIEW_RESOURCE_DIR_ENV: &str = "GITVANE_PREVIEW_RESOURCE_DIR";
const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
const MACOS_BUNDLE_RESOURCES: &str = "../Resources";
const LINUX_BUNDLE_RESOURCES: &str = "../share/gitvane";
const RUNNING_EVENT: &str = "running";
const LOG_EVENT: &str = "log";
const SESSION_ID_MISSING: &str = "preview VM session id is unavailable";
const LOG_POSITION_UNAVAILABLE: &str = "preview log position is unavailable";
const SIGNAL_UNAVAILABLE: &str = "preview signal handler is unavailable";
const ENDPOINT_UNAVAILABLE: &str = "endpoint unavailable";
const PREVIEW_STREAM_INTERVAL: Duration = Duration::from_secs(1);
const PREVIEW_STOP_TIMEOUT: Duration = Duration::from_secs(10);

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
    let Some(repository_path) = selected_repository(global, &identity) else {
        let output = unavailable_for(START, PreviewUnavailable::Repository)?;
        let code = output.exit_code();
        emit(output)?;
        return Ok(code);
    };
    let directory = match crate::data_dir::app_data_dir() {
        Ok(directory) => directory,
        Err(_) => {
            let output = unavailable_for(START, PreviewUnavailable::Storage)?;
            let code = output.exit_code();
            emit(output)?;
            return Ok(code);
        }
    };
    let store = match store::open_peer_sql_store(&directory) {
        Ok(store) => Arc::new(store),
        Err(_) => {
            let output = unavailable_for(START, PreviewUnavailable::Storage)?;
            let code = output.exit_code();
            emit(output)?;
            return Ok(code);
        }
    };
    if let PreviewStartOutcome::Unavailable(reason) = PreviewService::peer(Arc::clone(&store))
        .start(StartPreviewRequest {
            repository_path: repository_path.clone(),
            identity: identity.clone(),
        })
        .await?
        && reason != PreviewUnavailable::Guest
    {
        let output = unavailable_for(START, reason)?;
        let code = output.exit_code();
        emit(output)?;
        return Ok(code);
    }
    let Some(resource_dir) = resource_dir() else {
        let output = unavailable_for(START, PreviewUnavailable::Guest)?;
        let code = output.exit_code();
        emit(output)?;
        return Ok(code);
    };
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|_| Error::Ipc { detail: SIGNAL_UNAVAILABLE.to_owned() })?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| Error::Ipc { detail: SIGNAL_UNAVAILABLE.to_owned() })?;
    let service =
        PreviewService::from_resources(Arc::clone(&store), &directory, Some(&resource_dir));
    let outcome =
        service.start(StartPreviewRequest { repository_path, identity: identity.clone() }).await?;
    let session = match outcome {
        PreviewStartOutcome::Session(session) => session,
        PreviewStartOutcome::Unavailable(reason) => {
            let output = unavailable(START, &PreviewStartOutcome::Unavailable(reason), reason)?;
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
        let outcome = tokio::select! {
            _ = interval.tick() => service.session(identity.clone())?,
            _ = interrupt.recv() => {
                service.stop(identity.clone(), generation)?
            }
            _ = terminate.recv() => {
                service.stop(identity.clone(), generation)?
            }
        };
        let current = match outcome {
            PreviewSessionOutcome::Session(current) => current,
            PreviewSessionOutcome::Unavailable(reason) => {
                let output =
                    unavailable(START, &PreviewSessionOutcome::Unavailable(reason), reason)?;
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
        #[arg(value_parser = crate::parse_text)]
        pull_request_id: String,
        #[arg(value_parser = crate::parse_text)]
        revision: String,
    },
    #[command(about = "Inspect and configure preview proposals")]
    Config {
        #[command(subcommand)]
        command: PreviewConfigCommand,
    },
    #[command(about = EXPORT_ABOUT)]
    Export { pr: String },
    #[command(about = "Start a preview session")]
    Start {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
    },
    #[command(about = "Show a preview session")]
    Status {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
    },
    #[command(about = "Stop a preview session")]
    Stop {
        #[arg(value_parser = crate::parse_text)]
        session_id: String,
    },
    #[command(about = "Show preview session logs")]
    Logs {
        #[arg(value_parser = crate::parse_text)]
        session_id: String,
    },
    #[command(about = "Show the live preview endpoint")]
    Endpoint {
        #[arg(value_parser = crate::parse_text)]
        session_id: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewConfigCommand {
    #[command(about = "Show resolved preview configuration")]
    Show {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
    },
    Detect {
        pr: String,
    },
    Approve {
        pr: String,
        expected_proposal_digest: String,
    },
    #[command(about = "Save preview proposal layers")]
    Propose {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
        #[arg(value_parser = crate::parse_text)]
        layers: String,
        #[arg(value_parser = crate::parse_text)]
        context: String,
    },
    #[command(about = "Authorize a local preview configuration")]
    Authorize {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
        #[arg(value_parser = crate::parse_text)]
        authorization: String,
    },
}

fn parse<T: DeserializeOwned>(value: &str, reason: &'static str) -> Result<T, Failure> {
    serde_json::from_str(value).map_err(|_| Error::Validation { reason: reason.to_owned() }.into())
}

fn selected_repository(global: &GlobalArgs, identity: &PreviewIdentity) -> Option<String> {
    if identity.validate().is_err() {
        return None;
    }
    let (path, common) = repository_location(global)?;
    git_engine::preview_source_context(&path).ok()?;
    let actual = RepositoryIdentity::from_directory(&common).ok()?;
    (actual.as_str() == identity.repository_identity).then_some(path)
}

fn repository_location(global: &GlobalArgs) -> Option<(String, PathBuf)> {
    if global.remote.is_some() {
        return None;
    }
    let path = match &global.repo {
        Some(path) => path.clone(),
        None => std::env::current_dir().ok()?,
    };
    let path = path.canonicalize().ok()?;
    let path = path.to_str()?.to_owned();
    let common = git_engine::repository_identity(&path).ok()?;
    Some((path, common))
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
    let Some((_, common)) = repository_location(global) else {
        return unavailable_for(IDENTITY, PreviewUnavailable::Repository);
    };
    let directory = match crate::data_dir::app_data_dir() {
        Ok(directory) => directory,
        Err(_) => return unavailable_for(IDENTITY, PreviewUnavailable::Storage),
    };
    let store = match store::open_peer_sql_store(&directory) {
        Ok(store) => Arc::new(store),
        Err(_) => return unavailable_for(IDENTITY, PreviewUnavailable::Storage),
    };
    let outcome =
        PreviewService::peer(store).resolve_identity(&common, pull_request_id, revision).await;
    match outcome {
        PreviewIdentityOutcome::Identity(identity) => {
            let text = format!("{} {}\n", identity.pull_request_id, identity.revision);
            Output::new(IDENTITY, &PreviewIdentityOutcome::Identity(identity), text)
        }
        PreviewIdentityOutcome::Unavailable(reason) => {
            unavailable(IDENTITY, &PreviewIdentityOutcome::Unavailable(reason), reason)
        }
    }
}

fn unavailable<T: serde::Serialize>(
    command: &'static str,
    outcome: &T,
    reason: PreviewUnavailable,
) -> Result<Output, Failure> {
    Ok(Output::new(command, outcome, format!("unavailable ({reason:?})\n"))?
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
    let Some((path, common)) = repository_location(global) else {
        return unavailable_for(name, PreviewUnavailable::Repository);
    };
    let directory = match crate::data_dir::app_data_dir() {
        Ok(directory) => directory,
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    let sql = match store::open_peer_sql_store(&directory) {
        Ok(sql) => Arc::new(sql),
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    let service =
        PreviewService::from_resources(Arc::clone(&sql), &directory, resource_dir().as_deref());
    let id =
        RecordId::parse(pr).map_err(|_| Error::Validation { reason: INVALID_PR.to_owned() })?;
    let record = sql.find_pull_request(id).await?;
    let Some(record) = record else {
        return configuration_unavailable(name, export, PreviewUnavailable::PullRequest);
    };
    let identity = service.resolve_identity(&common, pr, record.head_oid.as_str()).await;
    let PreviewIdentityOutcome::Identity(identity) = identity else {
        let PreviewIdentityOutcome::Unavailable(reason) = identity else {
            return Err(Error::Validation { reason: INVALID_PR.to_owned() }.into());
        };
        return configuration_unavailable(name, export, reason);
    };
    if export {
        if let Some(settings) = service.settings(identity.clone())? {
            let outcome = workspace_runtime::preview_configuration::write_preview_configuration(
                &path,
                &settings.proposal,
            );
            return Output::new(name, &outcome, format!("{outcome:?}\n"));
        }
    }
    let context = match service.configuration_context(&path, &identity).await {
        Ok(context) => context,
        Err(reason) => return configuration_unavailable(name, export, reason),
    };
    let source = service.configuration_source(&path, &identity, &context, detection_only);
    if export {
        let outcome = match &source {
            PreviewConfigurationOutcome::Draft(draft) => {
                let settings = service.settings(identity)?;
                let proposal =
                    settings.as_ref().map_or(&draft.proposal, |settings| &settings.proposal);
                workspace_runtime::preview_configuration::write_preview_configuration(
                    &path, proposal,
                )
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
    if let Some(expected_proposal_digest) = expected_proposal_digest {
        service.approve(identity.clone(), expected_proposal_digest.clone())?;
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
    if let PreviewCommand::Identity { pull_request_id, revision } = &command {
        return run_identity(global, pull_request_id, revision).await;
    }
    if let PreviewCommand::Stop { session_id } = &command {
        return run_session_command(STOP, session_id, global).await;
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
        | PreviewCommand::Endpoint { .. } => {
            return unavailable_for(STATUS, PreviewUnavailable::Session);
        }
        PreviewCommand::Export { .. } => {
            return unavailable_for(CONFIG_EXPORT, PreviewUnavailable::Configuration);
        }
    };
    let identity: PreviewIdentity = parse(identity_text, INVALID_IDENTITY)?;
    let Some(repository_path) = selected_repository(global, &identity) else {
        return unavailable_for(name, PreviewUnavailable::Repository);
    };
    let directory = match crate::data_dir::app_data_dir() {
        Ok(directory) => directory,
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    let store = match store::open_peer_sql_store(&directory) {
        Ok(store) => Arc::new(store),
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    let service = PreviewService::peer(Arc::clone(&store));
    match command {
        PreviewCommand::Mapping => {
            Err(Error::Validation { reason: MAPPING_ABOUT.to_owned() }.into())
        }
        PreviewCommand::Config { command: PreviewConfigCommand::Show { .. } } => {
            settings_output(name, service.settings_outcome(identity))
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
                Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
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
                Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
            }
            Output::new(name, &(), AUTHORIZED.to_owned())
        }
        PreviewCommand::Start { .. } => {
            let resource_dir = resource_dir();
            let owner = PreviewService::from_resources(
                Arc::clone(&store),
                &directory,
                resource_dir.as_deref(),
            );
            let outcome = owner
                .start(StartPreviewRequest { repository_path, identity: identity.clone() })
                .await?;
            match outcome {
                PreviewStartOutcome::Session(session) => {
                    let record = match store.get_durable_preview_session(identity) {
                        Ok(Some(record)) if record.session.generation == session.generation => {
                            record
                        }
                        Ok(_) => return unavailable_for(name, PreviewUnavailable::Session),
                        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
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
                    unavailable(name, &PreviewStartOutcome::Unavailable(reason), reason)
                }
            }
        }
        PreviewCommand::Status { .. } => session_output(name, service.session(identity)?, false),
        PreviewCommand::Sources { .. }
        | PreviewCommand::Identity { .. }
        | PreviewCommand::Stop { .. }
        | PreviewCommand::Logs { .. }
        | PreviewCommand::Endpoint { .. } => unavailable_for(name, PreviewUnavailable::Session),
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
    let Some((path, _)) = repository_location(global) else {
        return unavailable_for(name, PreviewUnavailable::Repository);
    };
    if git_engine::preview_source_context(&path).is_err() {
        return unavailable_for(name, PreviewUnavailable::Repository);
    }
    let directory = match crate::data_dir::app_data_dir() {
        Ok(directory) => directory,
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    let store = match store::open_peer_sql_store(&directory) {
        Ok(store) => Arc::new(store),
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    let record = match store.get_durable_preview_session_by_id(session_id.to_owned()) {
        Ok(Some(record)) => record,
        Ok(None) => return unavailable_for(name, PreviewUnavailable::Session),
        Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
    };
    if selected_repository(global, &record.session.identity).is_none() {
        return unavailable_for(name, PreviewUnavailable::Repository);
    }
    let service = PreviewService::peer(Arc::clone(&store));
    if name == STOP {
        let outcome = service.stop_by_session_id(session_id)?;
        let PreviewSessionOutcome::Session(session) = &outcome else {
            return session_output(name, outcome, false);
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
                return unavailable_for(name, PreviewUnavailable::Guest);
            }
            tokio::time::sleep(PREVIEW_STREAM_INTERVAL).await;
            let current = match store.get_durable_preview_session_by_id(session_id.to_owned()) {
                Ok(Some(current)) => current,
                Ok(None) => return unavailable_for(name, PreviewUnavailable::Session),
                Err(_) => return unavailable_for(name, PreviewUnavailable::Storage),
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
                    None => unavailable_for(name, PreviewUnavailable::Guest),
                }
            }
            PreviewSessionOutcome::Session(_) => unavailable_for(name, PreviewUnavailable::Guest),
            PreviewSessionOutcome::Unavailable(reason) => unavailable_for(name, reason),
        }
    } else {
        session_output(name, service.session(record.session.identity)?, true)
    }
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
        None
    } else {
        let mut state = PreviewAdapterState::new(revision_root);
        match state.source_paths(&changed_paths) {
            Ok((paths, _)) if !paths.is_empty() => Some(paths),
            Ok(_) | Err(_) => None,
        }
    };
    let (status, source_paths, text) = match sources {
        Some(paths) => (PreviewManifestStatus::Ready, paths, READY_TEXT),
        None => (PreviewManifestStatus::Unavailable, Vec::new(), UNAVAILABLE_TEXT),
    };
    Output::new(
        SOURCES_COMMAND,
        &PreviewManifestResult { operation: SOURCES_COMMAND, status, source_paths },
        text.to_owned(),
    )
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
        (
            false,
            Failure::Local(
                Error::RepositoryNotFound { .. } | Error::RepositoryPathUnavailable { .. },
            ),
        ) => PreviewMappingUnavailable::Repository,
        (false, Failure::Local(Error::Store { .. })) => PreviewMappingUnavailable::Initialization,
        (
            true,
            Failure::Local(Error::Authentication { .. } | Error::RepositoryNotInSession { .. }),
        ) => PreviewMappingUnavailable::RemoteAuthorization,
        (true, _) if matches!(error.class(), ErrorClass::Transport | ErrorClass::Unavailable) => {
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
