use std::sync::Arc;

use clap::{Args, Subcommand, ValueEnum};
use gitvane_core::ai_help::{
    AiHelpStatus, AiHelpTestReport, ai_help_consent_service, ai_help_status, list_ai_help_models,
    set_ai_help_consent, set_ai_help_settings, test_ai_help_connection,
};
use serde::Serialize;
use shared_errors::Error;
use shared_types::account_registry::AccountId;
use shared_types::ai_help::{
    AiHelpModelAssignment, AiHelpProblem, AiHelpService, AiHelpServiceIdentity, AiHelpSettings,
};
use shared_types::endpoint::{RepositoryEndpoint, is_remote_endpoint, parse_repository_endpoint};

use super::{companion, history};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::views;

const PAID_SERVICE_NOTE: &str = "may cost money\n";
const LOCAL_SERVICE_NOTE: &str = "goes to a service on this computer\n";
const UNKNOWN_COST_NOTE: &str = "cost not known\n";
const KEY_STORED_YES: &str = "yes";
const KEY_STORED_NO: &str = "no";
const KEY_STORED_UNKNOWN: &str = "not known";
const NO_ACCOUNT: &str = "none, a service on this computer";
const INVALID_CONFIGURATION: &str = "choose --service local --address or --service account --account, and --model or all three function models";
const AI_DISABLED: &str = "AI help is off\n";
const MODEL_NOT_NAMED: &str = "the service did not name its model";
const CONSENT_NEEDS_TERMINAL: &str =
    "without a terminal, pass --allow with the address of the service, or --decline";
const CONSENT_PROMPT: &str = "Anything but y declines it [y/N] ";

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
        AiHelpService::Account { .. } => "account",
    }
}

fn problem_text(problem: AiHelpProblem) -> &'static str {
    match problem {
        AiHelpProblem::AccountUnavailable => {
            "the saved account is missing, disabled or incompatible"
        }
        AiHelpProblem::AddressNotAllowed => "the saved address is not allowed",
        AiHelpProblem::KeychainUnavailable => {
            "the system keychain did not open, so the key cannot be read"
        }
        AiHelpProblem::KeyMissing => "no key is stored for the saved account",
        AiHelpProblem::OpenAiKeysDisabled => "OpenAI API keys are switched off",
    }
}

fn status_text(status: &AiHelpStatus) -> String {
    let service = status.service.as_ref().map(service_text);
    let problem = status.problem.map(|problem| format!("problem: {}\n", problem_text(problem)));
    format!(
        "AI help: {}\n{}key stored: {}\n{}",
        service_label(&status.settings.service),
        String::from_iter(service),
        match status.key_present {
            Some(true) => KEY_STORED_YES,
            Some(false) => KEY_STORED_NO,
            None => KEY_STORED_UNKNOWN,
        },
        String::from_iter(problem)
    )
}

fn service_text(service: &AiHelpServiceIdentity) -> String {
    let account = match &service.account {
        Some(account) => format!("{} ({})", views::sanitize(&account.label), account.id),
        None => NO_ACCOUNT.to_owned(),
    };
    format!(
        "address: {}\nmodel: {}\naccount: {account}\n",
        views::sanitize(&service.address),
        views::sanitize(&service.models.distinct_models().join(", "))
    )
}

fn consent_text(repository: &str, service: &AiHelpServiceIdentity, allowed: bool) -> String {
    let answer = if allowed { "allowed" } else { "declined" };
    format!("AI help {answer} for {repository}\n{}", service_text(service))
}

fn test_text(report: &AiHelpTestReport) -> String {
    let answers = report
        .answers
        .iter()
        .map(|answer| {
            let model = match &answer.model {
                Some(model) => format!("model: {model}"),
                None => format!("asked for: {}\n{MODEL_NOT_NAMED}", views::sanitize(&answer.asked)),
            };
            format!("{model}\ntime: {:.1}s\n", answer.elapsed_ms as f64 / 1000.0)
        })
        .collect::<String>();
    let note = if report.local {
        LOCAL_SERVICE_NOTE
    } else if report.paid {
        PAID_SERVICE_NOTE
    } else {
        UNKNOWN_COST_NOTE
    };
    format!("{answers}{note}")
}

#[derive(Serialize)]
struct SavedConsent<'a> {
    repository: &'a str,
    service: &'a AiHelpServiceIdentity,
    allowed: bool,
}

fn named_service(address: &str, service: &AiHelpServiceIdentity) -> Result<(), Failure> {
    eprint!("{}", service_text(service));
    if address.trim_end_matches('/') == service.address.trim_end_matches('/') {
        return Ok(());
    }
    let reason = format!(
        "--allow names {}, but the saved service is {}; nothing was allowed",
        views::sanitize(address),
        views::sanitize(&service.address)
    );
    Err(Error::Validation { reason }.into())
}

async fn asked_consent(repository: &str, service: &AiHelpServiceIdentity) -> Result<bool, Failure> {
    history::require_terminal(CONSENT_NEEDS_TERMINAL)?;
    eprint!(
        "Allow AI help to send content of {repository} to this service?\n{}{CONSENT_PROMPT}",
        service_text(service)
    );
    let answer = companion::read_answer().await?;
    Ok(answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM))
}

async fn consent(store: Arc<store::SqlStore>, args: ConsentArgs) -> Result<Output, Failure> {
    let ConsentArgs { repository, allow, decline } = args;
    let endpoint = if is_remote_endpoint(&repository) {
        parse_repository_endpoint(&repository)?
    } else {
        RepositoryEndpoint::Local { path: repository.as_str().into() }
    };
    let service = ai_help_consent_service(Arc::clone(&store), endpoint.clone()).await?;
    let allowed = match (allow, decline) {
        (Some(address), _) => {
            named_service(&address, &service)?;
            true
        }
        (None, true) => false,
        (None, false) => asked_consent(&repository, &service).await?,
    };
    set_ai_help_consent(store, endpoint, service.clone(), allowed).await?;
    let saved = SavedConsent { repository: &repository, service: &service, allowed };
    Output::new("ai.consent", &saved, consent_text(&repository, &service, allowed))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ServiceArg {
    Local,
    Account,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct SetArgs {
    #[arg(long, value_enum)]
    pub service: ServiceArg,
    #[arg(long)]
    pub address: Option<String>,
    #[arg(
        long,
        help = "Existing account ID; add one with gv account model api-key openrouter <label>, or gv account model api-key compatible <label> --url <address> --model <model>; the key is read from standard input"
    )]
    pub account: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub message_model: Option<String>,
    #[arg(long)]
    pub explain_model: Option<String>,
    #[arg(long)]
    pub split_model: Option<String>,
}

impl SetArgs {
    fn settings(self) -> Result<AiHelpSettings, Error> {
        let service = match (self.service, self.address, self.account) {
            (ServiceArg::Local, Some(address), None) => AiHelpService::Local { address },
            (ServiceArg::Account, None, Some(account)) => AiHelpService::Account {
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

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ConsentArgs {
    #[arg(value_name = "REPOSITORY")]
    pub repository: String,
    #[arg(
        long,
        value_name = "SERVICE_ADDRESS",
        conflicts_with = "decline",
        help = "Allow the saved service, named by its address as gv ai status shows it"
    )]
    pub allow: Option<String>,
    #[arg(long)]
    pub decline: bool,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AiCommand {
    #[command(about = "Show the configured AI help service and whether a key is stored")]
    Status,
    #[command(about = "Configure AI help for this computer")]
    Set(SetArgs),
    #[command(
        about = "Allow or decline repository material for the configured service and models; asks when neither is given"
    )]
    Consent(ConsentArgs),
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
            let settings = args.settings()?;
            set_ai_help_settings(Arc::clone(&store), settings).await?;
            let status = ai_help_status(store).await?;
            Output::new("ai.set", &status, status_text(&status))
        }
        AiCommand::Consent(args) => consent(store, args).await,
        AiCommand::Off => {
            set_ai_help_settings(store, AiHelpSettings::default()).await?;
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
            let report = test_ai_help_connection(store, cancel).await?;
            let text = test_text(&report);
            Output::new("ai.test", &report, text)
        }
    }
}
