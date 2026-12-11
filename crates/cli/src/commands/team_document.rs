use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use workspace_runtime::team_document_sync::{TeamDocumentSyncRequest, peer_ref_name};

const SYNC_COMMAND: &str = "team-document.sync";
const SYNC_COMPLETE: &str = "Synced team document";
const SKIPPED_PREFIX: &str = "skipped team document refs: ";
const SKIPPED_SEPARATOR: &str = "; ";
const DEFAULT_REMOTE: &str = "origin";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TeamDocumentCommand {
    #[command(about = "Publish, push, fetch and merge a team document")]
    Sync {
        #[arg(help = "Document identifier", value_parser = crate::parse_text)]
        document: String,
        #[arg(
            long,
            default_value = DEFAULT_REMOTE,
            help = "Remote to sync with",
            value_parser = crate::parse_text
        )]
        remote: String,
    },
}

pub async fn run(command: TeamDocumentCommand, target: &Target) -> Result<Output, Failure> {
    let TeamDocumentCommand::Sync { document, remote } = command;
    let local = target.local()?;
    let peer = local.team_document_peer(&document).await?;
    let request = TeamDocumentSyncRequest {
        remote_name: remote,
        document,
        peer,
        environment: git_engine::GitEnvironmentPolicy::HonourCaller,
    };
    let (outcome, warning) = local.team_document_sync(request).await?;
    let text = format!(
        "{SYNC_COMPLETE} {} as peer {}: {} update(s) merged, {} node(s)",
        outcome.document,
        peer_ref_name(peer),
        outcome.merged_updates,
        outcome.nodes
    );
    let warning = match (warning, outcome.skipped.is_empty()) {
        (warning, true) => warning,
        (warning, false) => {
            let skipped = format!("{SKIPPED_PREFIX}{}", outcome.skipped.join(SKIPPED_SEPARATOR));
            match warning {
                Some(existing) => Some(format!("{existing}\n{skipped}")),
                None => Some(skipped),
            }
        }
    };
    Ok(Output::new(SYNC_COMMAND, &outcome, text)?.with_warning(warning))
}
