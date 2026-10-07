use clap::Subcommand;
use shared_errors::Error;
use shared_types::FeedbackDraft;

use crate::reply::{Failure, Output};

const INVALID_DRAFT: &str = "feedback draft payload is invalid";
const KINDS_COMMAND: &str = "feedback.kinds";
const SUBMIT_COMMAND: &str = "feedback.submit";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FeedbackCommand {
    #[command(about = "List available feedback kinds")]
    Kinds,
    #[command(about = "Submit feedback from a JSON draft")]
    Submit {
        #[arg(long, value_parser = crate::parse_text, help = "Feedback draft to submit")]
        draft: String,
    },
}

pub async fn run(command: FeedbackCommand) -> Result<Output, Failure> {
    match command {
        FeedbackCommand::Kinds => {
            let kinds = gitvane_core::feedback::kinds().await?;
            let text = kinds
                .iter()
                .map(|kind| format!("{}  {}\n", kind.id, kind.name))
                .collect::<Vec<_>>()
                .join("");
            Output::new(KINDS_COMMAND, &kinds, text)
        }
        FeedbackCommand::Submit { draft } => {
            let draft: FeedbackDraft = serde_json::from_str(&draft)
                .map_err(|_| Error::Validation { reason: INVALID_DRAFT.to_owned() })?;
            let receipt = gitvane_core::feedback::submit(draft).await?;
            Output::new(
                SUBMIT_COMMAND,
                &receipt,
                format!("Feedback submitted: {}\n", receipt.issue_id),
            )
        }
    }
}
