use clap::Subcommand;
use shared_types::preview::{PreviewMappingOutcome, PreviewMappingUnavailable};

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
                for file in &session.files {
                    text.push_str(&format!(
                        "{}  {:?}  {}\n",
                        file.path, file.status, file.rendered_instances
                    ));
                }
            }
            text
        }
        PreviewMappingOutcome::Unavailable(reason) => {
            let name = match reason {
                PreviewMappingUnavailable::Repository => "repository",
                PreviewMappingUnavailable::Worktree => "worktree",
                PreviewMappingUnavailable::StoppedPreview => "preview",
                PreviewMappingUnavailable::Session => "preview mapping",
                PreviewMappingUnavailable::RemoteSession => "remote session",
                PreviewMappingUnavailable::Storage => "storage",
            };
            format!("{name} unavailable\n")
        }
    };
    Output::new(COMMAND, &outcome, text)
}
