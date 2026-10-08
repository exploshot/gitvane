use std::sync::Arc;

use clap::Subcommand;
use serde::de::DeserializeOwned;
use shared_errors::{Error, ErrorClass};
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    PreviewIdentity, PreviewLocalAuthorization, PreviewProposalLayer, PreviewSessionOutcome,
    PreviewSettingsOutcome, PreviewStartOutcome, PreviewUnavailable, StartPreviewRequest,
};
use shared_types::repository_configuration::ResolutionContext;
use workspace_runtime::preview::PreviewService;

use crate::GlobalArgs;
use crate::reply::{Failure, Output};

const CONFIG_SHOW: &str = "preview.config.show";
const CONFIG_PROPOSE: &str = "preview.config.propose";
const CONFIG_AUTHORIZE: &str = "preview.config.authorize";
const START: &str = "preview.start";
const STATUS: &str = "preview.status";
const STOP: &str = "preview.stop";
const LOGS: &str = "preview.logs";
const INVALID_IDENTITY: &str = "identity must be a PreviewIdentity JSON object";
const INVALID_LAYERS: &str = "layers must be a PreviewProposalLayer JSON array";
const INVALID_CONTEXT: &str = "context must be a ResolutionContext JSON object";
const INVALID_AUTHORIZATION: &str = "authorization must be a PreviewLocalAuthorization JSON object";
const SAVED: &str = "preview proposal saved\n";
const AUTHORIZED: &str = "preview configuration authorized\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewCommand {
    #[command(about = "Inspect and configure preview proposals")]
    Config {
        #[command(subcommand)]
        command: PreviewConfigCommand,
    },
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
        identity: String,
        #[arg(value_parser = clap::value_parser!(u64))]
        generation: u64,
    },
    #[command(about = "Show preview session logs")]
    Logs {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewConfigCommand {
    #[command(about = "Show resolved preview configuration")]
    Show {
        #[arg(value_parser = crate::parse_text)]
        identity: String,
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
    if global.remote.is_some() || identity.validate().is_err() {
        return None;
    }
    let path = match &global.repo {
        Some(path) => path.clone(),
        None => std::env::current_dir().ok()?,
    };
    let path = path.canonicalize().ok()?;
    let path = path.to_str()?.to_owned();
    let common = git_engine::repository_identity(&path).ok()?;
    git_engine::preview_source_context(&path).ok()?;
    let actual = RepositoryIdentity::from_directory(&common).ok()?;
    (actual.as_str() == identity.repository_identity).then_some(path)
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
            Output::new(command, &PreviewSessionOutcome::Session(session), text)
        }
        PreviewSessionOutcome::Unavailable(reason) => {
            unavailable(command, &PreviewSessionOutcome::Unavailable(reason), reason)
        }
    }
}

pub async fn run(command: PreviewCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let (name, identity_text) = match &command {
        PreviewCommand::Config { command } => match command {
            PreviewConfigCommand::Show { identity } => (CONFIG_SHOW, identity),
            PreviewConfigCommand::Propose { identity, .. } => (CONFIG_PROPOSE, identity),
            PreviewConfigCommand::Authorize { identity, .. } => (CONFIG_AUTHORIZE, identity),
        },
        PreviewCommand::Start { identity } => (START, identity),
        PreviewCommand::Status { identity } => (STATUS, identity),
        PreviewCommand::Stop { identity, .. } => (STOP, identity),
        PreviewCommand::Logs { identity } => (LOGS, identity),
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
    let service = PreviewService::peer(store);
    match command {
        PreviewCommand::Config { command: PreviewConfigCommand::Show { .. } } => {
            settings_output(name, service.settings_outcome(identity))
        }
        PreviewCommand::Config {
            command: PreviewConfigCommand::Propose { layers, context, .. },
        } => {
            let layers: Vec<PreviewProposalLayer> = parse(&layers, INVALID_LAYERS)?;
            let context: ResolutionContext = parse(&context, INVALID_CONTEXT)?;
            match service.save_proposals(identity, layers, context) {
                Ok(()) => {}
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
            let outcome = service.start(StartPreviewRequest { repository_path, identity }).await?;
            match outcome {
                PreviewStartOutcome::Session(session) => {
                    let text = format!("{} {:?}\n", session.generation, session.phase);
                    Output::new(name, &PreviewStartOutcome::Session(session), text)
                }
                PreviewStartOutcome::Unavailable(reason) => {
                    unavailable(name, &PreviewStartOutcome::Unavailable(reason), reason)
                }
            }
        }
        PreviewCommand::Status { .. } => session_output(name, service.session(identity)?, false),
        PreviewCommand::Stop { generation, .. } => {
            session_output(name, service.stop(identity, generation)?, false)
        }
        PreviewCommand::Logs { .. } => session_output(name, service.session_logs(identity)?, true),
    }
}

fn unavailable_for(command: &'static str, reason: PreviewUnavailable) -> Result<Output, Failure> {
    match command {
        CONFIG_SHOW | CONFIG_PROPOSE | CONFIG_AUTHORIZE => {
            unavailable(command, &PreviewSettingsOutcome::Unavailable(reason), reason)
        }
        START => unavailable(command, &PreviewStartOutcome::Unavailable(reason), reason),
        _ => unavailable(command, &PreviewSessionOutcome::Unavailable(reason), reason),
    }
}
