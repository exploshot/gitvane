use clap::Subcommand;
use shared_errors::{Error, ErrorClass};
use shared_types::preview::{
    PreviewMappingOutcome, PreviewMappingSessionResult, PreviewMappingUnavailable,
};

use crate::reply::{Failure, Output};
use crate::target::Target;

const COMMAND: &str = "preview.mapping";
const MAPPING_ABOUT: &str = "Show changed file source to rendered mapping";

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum PreviewCommand {
    #[command(about = MAPPING_ABOUT)]
    Mapping,
}

pub async fn run(command: PreviewCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        PreviewCommand::Mapping => output(target.preview_mapping().await?),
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
    Output::new(COMMAND, &outcome, text)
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
