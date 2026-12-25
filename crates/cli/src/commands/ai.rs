use std::io::{IsTerminal, Read};
use std::sync::Arc;

use clap::{Args, Subcommand, ValueEnum};
use gitvane_core::ai_help::{
    AiHelpStatus, ai_help_status, list_ai_help_models, set_ai_help_settings,
    test_ai_help_connection,
};
use providers::model_keys::{MAX_MODEL_SECRET_BYTES, ModelSecret};
use shared_errors::Error;
use shared_types::account_registry::AccountId;
use shared_types::ai_help::{AiHelpModelAssignment, AiHelpService, AiHelpSettings};

use crate::data_dir;
use crate::reply::{Failure, Output};

const PAID_SERVICE_NOTE: &str = "may cost money\n";
const UNKNOWN_COST_NOTE: &str = "cost not known\n";
const KEY_STORED_YES: &str = "yes";
const KEY_STORED_NO: &str = "no";
const INVALID_CONFIGURATION: &str = "choose --service, --address for local/compatible or --account for openrouter, and --model or all three function models; OpenRouter reuses its account key";
const KEY_STDIN_REQUIRED: &str = "pipe the key to standard input with --key-stdin";
const KEY_READ_FAILED: &str = "could not read the key from standard input";
const AI_DISABLED: &str = "AI help is off\n";
const KEY_LINE_END_BYTES: usize = 2;

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn ai_store() -> Result<Arc<store::SqlStore>, Failure> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

fn service_label(service: &AiHelpService) -> &'static str {
    match service {
        AiHelpService::Off => "off",
        AiHelpService::Local { .. } => "local",
        AiHelpService::OpenRouter { .. } => "openrouter",
        AiHelpService::Compatible { .. } => "an own address",
    }
}

fn status_text(status: &AiHelpStatus) -> String {
    format!(
        "AI help: {}\nkey stored: {}\n",
        service_label(&status.settings.service),
        if status.key_present { KEY_STORED_YES } else { KEY_STORED_NO }
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ServiceArg {
    Local,
    Openrouter,
    Compatible,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct SetArgs {
    #[arg(long, value_enum)]
    pub service: ServiceArg,
    #[arg(long)]
    pub address: Option<String>,
    #[arg(long)]
    pub account: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub message_model: Option<String>,
    #[arg(long)]
    pub explain_model: Option<String>,
    #[arg(long)]
    pub split_model: Option<String>,
    #[arg(long, help = "Read this exact address's key from standard input")]
    pub key_stdin: bool,
}

impl SetArgs {
    fn settings(self) -> Result<AiHelpSettings, Error> {
        let service = match (self.service, self.address, self.account, self.key_stdin) {
            (ServiceArg::Local, Some(address), None, _) => AiHelpService::Local { address },
            (ServiceArg::Compatible, Some(address), None, _) => {
                AiHelpService::Compatible { address }
            }
            (ServiceArg::Openrouter, None, Some(account), false) => AiHelpService::OpenRouter {
                account: AccountId::try_from(account)
                    .map_err(|reason| Error::AccountRegistry { reason })?,
            },
            _ => return Err(invalid(INVALID_CONFIGURATION)),
        };
        let models = match (self.model, self.message_model, self.explain_model, self.split_model) {
            (Some(model), None, None, None) => AiHelpModelAssignment::Shared { model },
            (None, Some(message), Some(explain), Some(split)) => {
                AiHelpModelAssignment::PerFunction { message, explain, split }
            }
            _ => return Err(invalid(INVALID_CONFIGURATION)),
        };
        Ok(AiHelpSettings { service, models })
    }
}

fn read_key() -> Result<ModelSecret, Error> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(invalid(KEY_STDIN_REQUIRED));
    }
    let mut bytes = Vec::new();
    stdin
        .lock()
        .take((MAX_MODEL_SECRET_BYTES + KEY_LINE_END_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid(KEY_READ_FAILED))?;
    if bytes.ends_with(b"\n") {
        bytes.pop();
    }
    if bytes.ends_with(b"\r") {
        bytes.pop();
    }
    ModelSecret::new(bytes)
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AiCommand {
    #[command(about = "Show the configured AI help service and whether a key is stored")]
    Status,
    #[command(about = "Configure AI help for this computer")]
    Set(SetArgs),
    #[command(about = "List models using the configured service and its key")]
    Models,
    #[command(about = "Turn AI help off")]
    Off,
    #[command(about = "Send one harmless question and show the model, time and any error")]
    Test,
}

pub async fn run(command: AiCommand) -> Result<Output, Failure> {
    let store = ai_store()?;
    match command {
        AiCommand::Set(args) => {
            let key_stdin = args.key_stdin;
            let settings = args.settings()?;
            let key = if key_stdin { Some(read_key()?) } else { None };
            set_ai_help_settings(Arc::clone(&store), settings, key).await?;
            let status = ai_help_status(store).await?;
            Output::new("ai.set", &status, status_text(&status))
        }
        AiCommand::Off => {
            set_ai_help_settings(store, AiHelpSettings::default(), None).await?;
            Output::new("ai.off", &AiHelpSettings::default(), AI_DISABLED.to_owned())
        }
        AiCommand::Models => {
            let (_sender, cancel) = tokio::sync::watch::channel(false);
            let models = list_ai_help_models(store, cancel).await?;
            Output::new("ai.models", &models, models.join("\n"))
        }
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
                if answer.paid { PAID_SERVICE_NOTE } else { UNKNOWN_COST_NOTE }
            );
            Output::new("ai.test", &answer, text)
        }
    }
}
