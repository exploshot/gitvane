use clap::Subcommand;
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
        PreviewCommand::Mapping => output(target.preview_mapping().await),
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
                            text.push_str(&format!(
                                "{}  {:?}  {}\n",
                                file.path, file.status, file.rendered_instances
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

fn unavailable_name(reason: PreviewMappingUnavailable) -> &'static str {
    match reason {
        PreviewMappingUnavailable::Repository => "repository",
        PreviewMappingUnavailable::Worktree => "worktree",
        PreviewMappingUnavailable::StoppedPreview => "preview",
        PreviewMappingUnavailable::Session => "preview mapping",
        PreviewMappingUnavailable::RemoteSession => "remote session",
        PreviewMappingUnavailable::Storage => "storage",
    }
}
