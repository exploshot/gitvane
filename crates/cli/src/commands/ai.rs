use std::sync::Arc;

use clap::{Args, Subcommand, ValueEnum};
use gitvane_core::ai_help::{
    AiHelpAskResponse, AiHelpConsentClone, AiHelpConsentQuestion, AiHelpConsentRecord,
    AiHelpConsents, AiHelpPreparedRequest, AiHelpRequestDetails, AiHelpStatus, AiHelpTestReport,
    UnreadableAiHelpConsent, ai_help_consent_question, ai_help_status, list_ai_help_consents,
    list_ai_help_models, test_ai_help_connection,
};
use gitvane_core::explain::{
    answer_ai_help_consent, save_ai_help_settings, withdraw_ai_help_consent,
};
use serde::Serialize;
use shared_errors::{AiHelpRefusal, Error};
use shared_types::account_registry::AccountId;
use shared_types::ai_help::{
    AiHelpConsentScope, AiHelpConsentState, AiHelpModelAssignment, AiHelpProblem, AiHelpService,
    AiHelpServiceIdentity, AiHelpSettings,
};
use shared_types::endpoint::{RepositoryEndpoint, is_remote_endpoint, parse_repository_endpoint};
use workspace_runtime::explain_answers::ExplainAnswers;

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
    "without a terminal, pass --allow with the address of the service and --model, or --decline";
const CONSENT_ALLOWED: &str = "allowed";
const CONSENT_DECLINED: &str = "declined";
const CONSENT_FOR_EARLIER_CLONE: &str = "made for an earlier copy of this folder, not used";
const CONSENT_FOLDER_UNREADABLE: &str = "this folder cannot be read now, not used";
const CONSENT_UNREADABLE: &str = "this choice cannot be read, not used";
const CONSENT_ID_UNKNOWN: &str = "no saved choice has this ID; gv ai status lists them";
const ACCOUNT_REMOVED: &str = "account removed";
const FOLDER_UNKNOWN: &str = "folder not known";
const SAVED_CHOICES: &str = "saved choices, remove one with gv ai forget <ID>:\n";
const CONSENT_PROMPT: &str = "Anything but y declines it [y/N] ";

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn ai_store() -> Result<Arc<store::SqlStore>, Failure> {
    Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))
}

fn saved_answers() -> Result<ExplainAnswers, Failure> {
    Ok(ExplainAnswers::File(data_dir::app_data_dir()?))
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
    service_model_text(service, &service.models.distinct_models().join(", "))
}

pub(crate) fn service_model_text(service: &AiHelpServiceIdentity, model: &str) -> String {
    let account = match &service.account {
        Some(account) => format!("{} ({})", views::sanitize(&account.label), account.id),
        None => NO_ACCOUNT.to_owned(),
    };
    format!(
        "address: {}\nmodel: {}\naccount: {account}\n",
        views::sanitize(&service.address),
        views::sanitize(model)
    )
}

const REQUEST_PAID_NOTE: &str = "this request may cost money\n";
const REQUEST_LOCAL_NOTE: &str = "this request costs nothing (local service)\n";
const REQUEST_LEFT_OUT: &str = "left out";
const REQUEST_SHORTENED: &str = "shortened";
const REQUEST_NAMED_ONLY: &str = "only the name is sent";
const REQUEST_NO_CONTENT: &str = "binary or kept in Git LFS";
const REQUEST_LEFT_OUT_NONE: &str = "nothing was left out\n";
pub(crate) const SIZE_CONFIRM_PROMPT: &str = "Send this much? [y/N] ";
pub(crate) const SIZE_CONFIRM_REQUIRED: &str =
    "nothing was sent: the first request that may cost money needs a terminal to confirm its size";
pub(crate) const SIZE_CONFIRM_DECLINED: &str = "the request size was not confirmed";

pub(crate) async fn approve_request(
    prepared: AiHelpPreparedRequest,
) -> Result<AiHelpPreparedRequest, Failure> {
    let details = prepared.details();
    match details.consent {
        AiHelpConsentState::Granted | AiHelpConsentState::NotRequired => {}
        AiHelpConsentState::Declined => {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentDeclined }.into());
        }
        AiHelpConsentState::NeedsConsent => {
            return Err(Error::AiHelp { reason: AiHelpRefusal::ConsentRequired }.into());
        }
    }
    eprint!("{}", request_text(details));
    if !details.size_must_be_shown {
        return Ok(prepared);
    }
    confirm(SIZE_CONFIRM_PROMPT, SIZE_CONFIRM_REQUIRED, SIZE_CONFIRM_DECLINED).await?;
    Ok(prepared.size_shown())
}

pub(crate) fn report_response(response: &AiHelpAskResponse) {
    let model = match response.model.as_deref() {
        Some(model) => model,
        None => MODEL_NOT_NAMED,
    };
    let seconds = response.elapsed_ms as f64 / 1000.0;
    eprintln!("answered by: {}, time: {seconds:.1}s", views::sanitize(model));
    if response.cut_off {
        eprintln!("the answer was cut off before it finished");
    }
    if let Some(paid_use_unsaved) = &response.paid_use_unsaved {
        eprintln!("{}", views::sanitize(paid_use_unsaved));
    }
}

pub(crate) fn request_text(details: &AiHelpRequestDetails) -> String {
    let cost = if details.local {
        REQUEST_LOCAL_NOTE
    } else if details.may_cost_money {
        REQUEST_PAID_NOTE
    } else {
        ""
    };
    let omitted = details
        .omitted
        .iter()
        .map(|entry| (REQUEST_LEFT_OUT, &entry.path, entry.reason.to_string()));
    let shortened = details
        .shortened
        .iter()
        .map(|entry| (REQUEST_SHORTENED, &entry.path, entry.reason.to_string()));
    let named_only = details
        .named_only
        .iter()
        .map(|path| (REQUEST_NAMED_ONLY, path, REQUEST_NO_CONTENT.to_owned()));
    let mut left_out: String = omitted
        .chain(shortened)
        .chain(named_only)
        .map(|(label, path, reason)| {
            format!("{label}: {} ({})\n", views::sanitize(path), views::sanitize(&reason))
        })
        .collect();
    if left_out.is_empty() {
        left_out.push_str(REQUEST_LEFT_OUT_NONE);
    }
    format!(
        "{}size: {} bytes, about {} estimated tokens\n{cost}{left_out}",
        service_model_text(&details.service, &details.model),
        details.request_bytes,
        details.estimated_tokens
    )
}

pub(crate) async fn confirm(prompt: &str, required: &str, declined: &str) -> Result<(), Failure> {
    history::require_terminal(required)?;
    eprint!("{prompt}");
    let answer = companion::read_answer().await?;
    if answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM) {
        return Ok(());
    }
    Err(Error::Validation { reason: declined.to_owned() }.into())
}

fn repository_text(question: &AiHelpConsentQuestion) -> String {
    let below = question
        .named_folder()
        .map(|named| format!("you named {}, which lies below it\n", views::sanitize(named)));
    format!(
        "repository: {}\n{}",
        views::sanitize(question.repository_directory()),
        String::from_iter(below)
    )
}

fn consent_text(question: &AiHelpConsentQuestion, allowed: bool) -> String {
    let answer = if allowed { CONSENT_ALLOWED } else { CONSENT_DECLINED };
    let covers = if allowed { format!("{}\n", question.scope().asked()) } else { String::new() };
    format!(
        "AI help {answer}\n{}{}{covers}",
        repository_text(question),
        service_text(question.service())
    )
}

fn saved_consent_text(record: &AiHelpConsentRecord) -> String {
    let answer = match (record.made_for, record.granted) {
        (AiHelpConsentClone::Earlier, _) => CONSENT_FOR_EARLIER_CLONE,
        (AiHelpConsentClone::Unreadable, _) => CONSENT_FOLDER_UNREADABLE,
        (AiHelpConsentClone::Current, true) => CONSENT_ALLOWED,
        (AiHelpConsentClone::Current, false) => CONSENT_DECLINED,
    };
    let account = match &record.account_label {
        Some(label) => views::sanitize(label),
        None => ACCOUNT_REMOVED.to_owned(),
    };
    format!(
        "{} {}: {answer} for {} ({}, {}, {account})\n",
        record.id,
        views::sanitize(&record.repository_directory),
        record.scope,
        views::sanitize(&record.address),
        views::sanitize(&record.model)
    )
}

fn unreadable_consent_text(record: &UnreadableAiHelpConsent) -> String {
    let directory = match &record.repository_directory {
        Some(directory) => views::sanitize(directory),
        None => FOLDER_UNKNOWN.to_owned(),
    };
    format!(
        "{} {directory}: {CONSENT_UNREADABLE} ({})\n",
        record.id,
        views::sanitize(&record.reason)
    )
}

fn consents_text(consents: &AiHelpConsents) -> String {
    let choices = consents
        .readable
        .iter()
        .map(saved_consent_text)
        .chain(consents.unreadable.iter().map(unreadable_consent_text))
        .collect::<String>();
    if choices.is_empty() { choices } else { format!("{SAVED_CHOICES}{choices}") }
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
    named_folder: Option<&'a str>,
    service: &'a AiHelpServiceIdentity,
    scope: AiHelpConsentScope,
    allowed: bool,
}

#[derive(Serialize)]
struct StatusReport<'a> {
    #[serde(flatten)]
    status: &'a AiHelpStatus,
    consents: &'a AiHelpConsents,
}

#[derive(Serialize)]
struct ForgottenConsent<'a> {
    forgotten: &'a str,
}

fn require_named_service(
    address: &str,
    models: &[String],
    service: &AiHelpServiceIdentity,
) -> Result<(), Failure> {
    let saved = service.models.distinct_models();
    if address.trim_end_matches('/') == service.address.trim_end_matches('/')
        && saved.iter().all(|saved| models.iter().any(|named| named == saved))
        && models.iter().all(|named| saved.contains(&named.as_str()))
    {
        return Ok(());
    }
    let reason = format!(
        "--allow names {} with {}, but the saved service is {} with {}; nothing was allowed",
        views::sanitize(address),
        views::sanitize(&models.join(", ")),
        views::sanitize(&service.address),
        views::sanitize(&saved.join(", "))
    );
    Err(Error::Validation { reason }.into())
}

async fn asked_consent(question: &AiHelpConsentQuestion) -> Result<bool, Failure> {
    history::require_terminal(CONSENT_NEEDS_TERMINAL)?;
    eprint!(
        "Allow AI help to send content of this repository to this service?\n{}{}{}\n{CONSENT_PROMPT}",
        repository_text(question),
        service_text(question.service()),
        question.scope().asked()
    );
    let answer = companion::read_answer().await?;
    Ok(answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM))
}

async fn consent(store: Arc<store::SqlStore>, args: ConsentArgs) -> Result<Output, Failure> {
    let ConsentArgs { repository, allow, model, decline } = args;
    let endpoint = if is_remote_endpoint(&repository) {
        parse_repository_endpoint(&repository)?
    } else {
        RepositoryEndpoint::Local { path: repository.into() }
    };
    let question =
        ai_help_consent_question(Arc::clone(&store), endpoint, AiHelpConsentScope::History).await?;
    let allowed = match (allow, decline) {
        (Some(address), _) => {
            require_named_service(&address, &model, question.service())?;
            true
        }
        (None, true) => false,
        (None, false) => asked_consent(&question).await?,
    };
    answer_ai_help_consent(store, saved_answers()?, question.clone(), allowed).await?;
    let saved = SavedConsent {
        repository: question.repository_directory(),
        named_folder: question.named_folder(),
        service: question.service(),
        scope: question.scope(),
        allowed,
    };
    Output::new("ai.consent", &saved, consent_text(&question, allowed))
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
        requires = "model",
        conflicts_with = "decline",
        help = "Allow the saved service, named by its address and --model as gv ai status shows them"
    )]
    pub allow: Option<String>,
    #[arg(
        long,
        value_name = "MODEL",
        requires = "allow",
        help = "Model of the saved service; repeat it for every model in use"
    )]
    pub model: Vec<String>,
    #[arg(long)]
    pub decline: bool,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AiCommand {
    #[command(
        about = "Show the configured AI help service, whether a key is stored and the saved repository choices"
    )]
    Status,
    #[command(about = "Configure AI help for this computer")]
    Set(SetArgs),
    #[command(
        about = "Allow or decline commit messages, Explain and Split for this repository, with its staged and unstaged changes and its history, for the configured service and models; asks when neither is given"
    )]
    Consent(ConsentArgs),
    #[command(about = "Remove a saved repository choice, also one that cannot be read")]
    Forget {
        #[arg(value_name = "ID", help = "ID of the choice as gv ai status shows it")]
        id: String,
    },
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
            save_ai_help_settings(Arc::clone(&store), saved_answers()?, settings).await?;
            let status = ai_help_status(store).await?;
            Output::new("ai.set", &status, status_text(&status))
        }
        AiCommand::Consent(args) => consent(store, args).await,
        AiCommand::Forget { id } => {
            if !withdraw_ai_help_consent(store, saved_answers()?, id.clone()).await? {
                return Err(invalid(CONSENT_ID_UNKNOWN).into());
            }
            let text = format!("forgot {id}\n");
            Output::new("ai.forget", &ForgottenConsent { forgotten: &id }, text)
        }
        AiCommand::Off => {
            save_ai_help_settings(store, saved_answers()?, AiHelpSettings::default()).await?;
            Output::new("ai.off", &AiHelpSettings::default(), AI_DISABLED.to_owned())
        }
        AiCommand::Models => {
            let (_sender, cancel) = tokio::sync::watch::channel(false);
            let models = list_ai_help_models(store, cancel).await?;
            Output::new("ai.models", &models, models.join("\n"))
        }
        AiCommand::Status => {
            let status = ai_help_status(Arc::clone(&store)).await?;
            let consents = list_ai_help_consents(store).await?;
            let text = format!("{}{}", status_text(&status), consents_text(&consents));
            Output::new("ai.status", &StatusReport { status: &status, consents: &consents }, text)
        }
        AiCommand::Test => {
            let (_sender, cancel) = tokio::sync::watch::channel(false);
            let report = test_ai_help_connection(store, cancel).await?;
            let text = test_text(&report);
            Output::new("ai.test", &report, text)
        }
    }
}
