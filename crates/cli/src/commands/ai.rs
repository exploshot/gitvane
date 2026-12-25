use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::ai_help::{AiHelpStatus, ai_help_status, test_ai_help_connection};
use shared_types::ai_help::AiHelpService;

use crate::data_dir;
use crate::reply::{Failure, Output};

const PAID_SERVICE_NOTE: &str = "paid service\n";
const KEY_STORED_YES: &str = "yes";
const KEY_STORED_NO: &str = "no";

fn ai_store() -> Result<Arc<store::SqlStore>, Failure> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

fn service_label(service: &AiHelpService) -> &'static str {
    match service {
        AiHelpService::Off => "off",
        AiHelpService::ConnectedAccount { .. } => "connected account",
        AiHelpService::Local { .. } => "local",
        AiHelpService::OpenRouter => "openrouter",
        AiHelpService::Compatible { .. } => "an own address",
    }
}

fn status_text(status: &AiHelpStatus) -> String {
    format!(
        "AI help: {}\nkey stored: {}\n",
        service_label(&status.settings.service),
        if status.key_present { KEY_STORED_YES } else { KEY_STORED_NO },
    )
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AiCommand {
    #[command(about = "Show the configured AI help service and whether a key is stored")]
    Status,
    #[command(about = "Send one harmless question and show the model, time and any error")]
    Test,
}

pub async fn run(command: AiCommand) -> Result<Output, Failure> {
    let store = ai_store()?;
    match command {
        AiCommand::Status => {
            let status = ai_help_status(store).await?;
            let text = status_text(&status);
            Output::new("ai.status", &status, text)
        }
        AiCommand::Test => {
            let (_sender, cancel) = tokio::sync::watch::channel(false);
            let answer = test_ai_help_connection(store, cancel).await?;
            let text = format!(
                "model: {}\ntime: {:.1}s\n{}",
                answer.model,
                answer.elapsed_ms as f64 / 1000.0,
                if answer.paid { PAID_SERVICE_NOTE } else { "" },
            );
            Output::new("ai.test", &answer, text)
        }
    }
}
