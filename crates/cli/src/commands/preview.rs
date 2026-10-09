use std::path::PathBuf;

use clap::Subcommand;
use serde::Serialize;
use workspace_runtime::preview_adapter::PreviewAdapterState;

use crate::GlobalArgs;
use crate::reply::{Failure, Output};

const SOURCES_COMMAND: &str = "preview.sources";
const SOURCES_ABOUT: &str = "Inspect changed source files in a preview revision";
const ROOT_HELP: &str = "Directory containing the immutable preview revision";
const PATH_HELP: &str = "Changed file relative to the preview revision";
const READY_TEXT: &str = "preview source manifest ready";
const UNAVAILABLE_TEXT: &str = "preview source manifest unavailable";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewCommand {
    #[command(about = SOURCES_ABOUT)]
    Sources {
        #[arg(value_name = "REVISION_ROOT", value_parser = crate::parse_path, help = ROOT_HELP)]
        revision_root: PathBuf,
        #[arg(long = "changed-path", value_name = "PATH", help = PATH_HELP, value_parser = crate::parse_text)]
        changed_paths: Vec<String>,
    },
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

pub fn run(command: PreviewCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        PreviewCommand::Sources { revision_root, changed_paths } => {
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
    }
}
