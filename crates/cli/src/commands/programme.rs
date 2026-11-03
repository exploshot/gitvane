use clap::Subcommand;

use crate::reply::{Failure, Output};

const APPROVE_COMMAND: &str = "programme.approve";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProgrammeCommand {
    #[command(about = "Approve one programme PR for its current content")]
    Approve {
        #[arg(help = "Programme identifier")]
        programme_id: String,
        #[arg(help = "Unique PR key within the programme")]
        pr_key: String,
        #[arg(long, help = "Expected programme revision")]
        revision: i64,
        #[arg(long, help = "Current PR content SHA-256")]
        content_hash: String,
    },
}

pub async fn run(command: ProgrammeCommand) -> Result<Output, Failure> {
    let directory = crate::data_dir::app_data_dir()?;
    let store = store::open_peer_sql_store(&directory)?;
    match command {
        ProgrammeCommand::Approve { programme_id, pr_key, revision, content_hash } => {
            let receipt = workspace_runtime::programme::approve(
                &store,
                &programme_id,
                &pr_key,
                revision,
                &content_hash,
            )?;
            Output::new(
                APPROVE_COMMAND,
                &receipt,
                format!("Approved {} at revision {}\n", pr_key, receipt.programme_revision),
            )
        }
    }
}
