use std::sync::Arc;

use clap::{Args, Subcommand, ValueEnum};
use gitvane_core::ai_help::{
    AiHelpAskResponse, AiHelpConsentClone, AiHelpConsentQuestion, AiHelpConsentRecord,
    AiHelpConsents, AiHelpPreparedRequest, AiHelpRequestDetails, AiHelpStatus, AiHelpTestReport,
    UnreadableAiHelpConsent, ai_help_consent_question, ai_help_status, list_ai_help_consents,
    list_ai_help_models, test_ai_help_connection,
};
use gitvane_core::code_meaning::{code_meaning_choice, switch_code_meaning};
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
use texts::ai_help::{consent_asked, consent_scope, left_out, shortened};
use workspace_runtime::explain_answers::ExplainAnswers;

use super::{companion, history};
use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::views;

const INVALID_CONFIGURATION: &str = "choose --service local --address or --service account --account, and --model or all three function models";
const CONSENT_NEEDS_TERMINAL: &str =
    "without a terminal, pass --allow with the address of the service and --model, or --decline";
const CONSENT_ID_UNKNOWN: &str = "no saved choice has this ID; gv ai status lists them";

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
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

fn problem_text(problem: AiHelpProblem) -> texts::Text {
    match problem {
        AiHelpProblem::AccountUnavailable => copy::AI_PROBLEM_ACCOUNT,
        AiHelpProblem::AddressNotAllowed => copy::AI_PROBLEM_ADDRESS,
        AiHelpProblem::KeychainUnavailable => copy::AI_PROBLEM_KEYCHAIN,
        AiHelpProblem::KeyMissing => copy::AI_PROBLEM_KEY_MISSING,
        AiHelpProblem::OpenAiKeysDisabled => copy::AI_PROBLEM_OPENAI_OFF,
    }
}

fn status_text(status: &AiHelpStatus) -> String {
    let service = status.service.as_ref().map(service_text);
    let problem =
        status.problem.map(|problem| format!("{}\n", copy::ai_problem(problem_text(problem))));
    let stored = match status.key_present {
        Some(true) => copy::COMMON_YES,
        Some(false) => copy::COMMON_NO,
        None => copy::AI_KEY_UNKNOWN,
    };
    format!(
        "{}\n{}{}\n{}",
        copy::ai_status(service_label(&status.settings.service)),
        String::from_iter(service),
        copy::ai_key_stored(stored),
        String::from_iter(problem)
    )
}

fn service_text(service: &AiHelpServiceIdentity) -> String {
    service_model_text(service, &service.models.distinct_models().join(", "))
}

pub(crate) fn service_model_text(service: &AiHelpServiceIdentity, model: &str) -> String {
    let account = match &service.account {
        Some(account) => format!("{} ({})", views::sanitize(&account.label), account.id),
        None => copy::AI_NO_ACCOUNT.to_string(),
    };
    format!(
        "{}\n{}\n{}\n",
        copy::ai_address(views::sanitize(&service.address)),
        copy::ai_model(views::sanitize(model)),
        copy::ai_account(account)
    )
}

const SIZE_CONFIRM_REQUIRED: &str =
    "nothing was sent: the first request that may cost money needs a terminal to confirm its size";
const SIZE_CONFIRM_DECLINED: &str = "the request size was not confirmed";

pub(crate) async fn approve_request(
    prepared: AiHelpPreparedRequest,
) -> Result<AiHelpPreparedRequest, Failure> {
    let must_be_shown = approve_details(prepared.details()).await?;
    Ok(if must_be_shown { prepared.size_shown() } else { prepared })
}

pub(crate) async fn approve_details(details: &AiHelpRequestDetails) -> Result<bool, Failure> {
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
    if details.size_must_be_shown {
        confirm(&copy::ASK_SEND_SIZE, SIZE_CONFIRM_REQUIRED, SIZE_CONFIRM_DECLINED).await?;
    }
    Ok(details.size_must_be_shown)
}

pub(crate) fn report_response(response: &AiHelpAskResponse) {
    let model = match response.model.as_deref() {
        Some(model) => model,
        None => &copy::AI_MODEL_NOT_NAMED,
    };
    let seconds = response.elapsed_ms as f64 / 1000.0;
    eprintln!("{}", copy::ai_answered_by(views::sanitize(model), format!("{seconds:.1}")));
    report_notices(response);
}

pub(crate) fn report_notices(response: &AiHelpAskResponse) {
    if response.cut_off {
        eprintln!("{}", copy::AI_CUT_OFF);
    }
    if let Some(paid_use_unsaved) = &response.paid_use_unsaved {
        eprintln!("{}", views::sanitize(paid_use_unsaved));
    }
}

fn request_text(details: &AiHelpRequestDetails) -> String {
    let cost = if details.local {
        format!("{}\n", copy::AI_REQUEST_LOCAL)
    } else if details.may_cost_money {
        format!("{}\n", copy::AI_REQUEST_PAID)
    } else {
        String::new()
    };
    let omitted = details
        .omitted
        .iter()
        .map(|entry| (copy::AI_REQUEST_LEFT_OUT, &entry.path, left_out(&entry.reason)));
    let cut_down = details
        .shortened
        .iter()
        .map(|entry| (copy::AI_REQUEST_SHORTENED, &entry.path, shortened(entry.reason).to_owned()));
    let named_only = details
        .named_only
        .iter()
        .map(|path| (copy::AI_REQUEST_NAMED_ONLY, path, copy::AI_REQUEST_NO_CONTENT.to_string()));
    let mut kept_back: String = omitted
        .chain(cut_down)
        .chain(named_only)
        .map(|(label, path, reason)| {
            format!("{label}: {} ({})\n", views::sanitize(path), views::sanitize(&reason))
        })
        .collect();
    if kept_back.is_empty() {
        kept_back = format!("{}\n", copy::AI_REQUEST_NOTHING_LEFT_OUT);
    }
    format!(
        "{}{}\n{cost}{kept_back}",
        service_model_text(&details.service, &details.model),
        copy::ai_request_size(details.request_bytes, details.estimated_tokens)
    )
}

pub(crate) async fn confirm(prompt: &str, required: &str, declined: &str) -> Result<(), Failure> {
    history::require_terminal(required)?;
    eprint!("{prompt} ");
    let answer = companion::read_answer().await?;
    if answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM) {
        return Ok(());
    }
    Err(Error::Validation { reason: declined.to_owned() }.into())
}

fn repository_text(question: &AiHelpConsentQuestion) -> String {
    let below = question
        .named_folder()
        .map(|named| format!("{}\n", copy::ai_named_below(views::sanitize(named))));
    format!(
        "{}\n{}",
        copy::ai_repository(views::sanitize(question.repository_directory())),
        String::from_iter(below)
    )
}

fn consent_text(question: &AiHelpConsentQuestion, allowed: bool) -> String {
    let answer = if allowed { copy::AI_ALLOWED } else { copy::AI_DECLINED };
    let covers =
        if allowed { format!("{}\n", consent_asked(question.scope())) } else { String::new() };
    format!("{answer}\n{}{}{covers}", repository_text(question), service_text(question.service()))
}

fn saved_consent_text(record: &AiHelpConsentRecord) -> String {
    let answer = match (record.made_for, record.granted) {
        (AiHelpConsentClone::Earlier, _) => copy::AI_SAVED_EARLIER,
        (AiHelpConsentClone::Unreadable, _) => copy::AI_SAVED_FOLDER_UNREADABLE,
        (AiHelpConsentClone::Current, true) => copy::AI_SAVED_ALLOWED,
        (AiHelpConsentClone::Current, false) => copy::AI_SAVED_DECLINED,
    };
    let account = match &record.account_label {
        Some(label) => views::sanitize(label),
        None => copy::AI_ACCOUNT_REMOVED.to_string(),
    };
    let line = copy::ai_saved_line(
        &record.id,
        views::sanitize(&record.repository_directory),
        answer,
        consent_scope(record.scope),
        views::sanitize(&record.address),
        views::sanitize(&record.model),
        account,
    );
    format!("{line}\n")
}

fn unreadable_consent_text(record: &UnreadableAiHelpConsent) -> String {
    let directory = match &record.repository_directory {
        Some(directory) => views::sanitize(directory),
        None => copy::AI_FOLDER_UNKNOWN.to_string(),
    };
    let line = copy::ai_saved_broken(
        &record.id,
        directory,
        copy::AI_SAVED_UNREADABLE,
        views::sanitize(&record.reason),
    );
    format!("{line}\n")
}

fn consents_text(consents: &AiHelpConsents) -> String {
    let choices = consents
        .readable
        .iter()
        .map(saved_consent_text)
        .chain(consents.unreadable.iter().map(unreadable_consent_text))
        .collect::<String>();
    if choices.is_empty() { choices } else { format!("{}\n{choices}", copy::AI_SAVED_TITLE) }
}

fn test_text(report: &AiHelpTestReport) -> String {
    let answers = report
        .answers
        .iter()
        .map(|answer| {
            let model = match &answer.model {
                Some(model) => copy::ai_model(model),
                None => format!(
                    "{}\n{}",
                    copy::ai_asked_for(views::sanitize(&answer.asked)),
                    copy::AI_MODEL_NOT_NAMED
                ),
            };
            let time = copy::ai_time(format!("{:.1}", answer.elapsed_ms as f64 / 1000.0));
            format!("{model}\n{time}\n")
        })
        .collect::<String>();
    let note = if report.local {
        copy::AI_LOCAL_NOTE
    } else if report.paid {
        copy::COMMON_MAY_COST_MONEY
    } else {
        copy::AI_UNKNOWN_COST_NOTE
    };
    format!("{answers}{note}\n")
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
    code_search_model: Option<String>,
}

#[derive(Serialize)]
struct CodeSearchState {
    model: Option<String>,
}

async fn code_search_model(store: Arc<store::SqlStore>) -> Result<Option<String>, Failure> {
    let status = ai_help_status(Arc::clone(&store)).await?;
    let choice = code_meaning_choice(store).await?;
    Ok(choice.filter(|choice| choice.service == status.settings.service).map(|choice| choice.model))
}

fn code_search_text(model: Option<&str>) -> String {
    match model {
        Some(model) => copy::ai_code_search_on(views::sanitize(model)),
        None => copy::AI_CODE_SEARCH_OFF.to_string(),
    }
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
        "{}\n{}{}{}\n{} ",
        copy::ASK_AI_CONSENT,
        repository_text(question),
        service_text(question.service()),
        consent_asked(question.scope()),
        copy::ASK_DECLINE
    );
    let answer = companion::read_answer().await?;
    Ok(answer.trim().eq_ignore_ascii_case(companion::PAIR_CONFIRM))
}

async fn consent(store: Arc<store::SqlStore>, args: ConsentArgs) -> Result<Output, Failure> {
    let ConsentArgs { repository, allow, model, decline, code_search } = args;
    let endpoint = if is_remote_endpoint(&repository) {
        parse_repository_endpoint(&repository)?
    } else {
        RepositoryEndpoint::Local { path: repository.into() }
    };
    let scope =
        if code_search { AiHelpConsentScope::CodeSearch } else { AiHelpConsentScope::History };
    let question = ai_help_consent_question(Arc::clone(&store), endpoint, scope).await?;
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
    #[arg(long, help = "Decide for code search by meaning instead of the AI help")]
    pub code_search: bool,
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
    #[command(
        about = "Show or switch code search by meaning; off by default, and a model account also needs gv ai consent --code-search per repository"
    )]
    CodeSearch {
        #[arg(
            long,
            value_name = "MODEL",
            conflicts_with = "off",
            help = "Switch it on with this model of the saved service; code and searches are sent to that service"
        )]
        model: Option<String>,
        #[arg(long, help = "Switch it off")]
        off: bool,
    },
    #[command(about = "Send one harmless question and show the model, time and any error")]
    Test,
}

pub async fn run(command: AiCommand) -> Result<Output, Failure> {
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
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
            let text = format!("{}\n", copy::ai_forgot(&id));
            Output::new("ai.forget", &ForgottenConsent { forgotten: &id }, text)
        }
        AiCommand::Off => {
            save_ai_help_settings(store, saved_answers()?, AiHelpSettings::default()).await?;
            Output::line("ai.off", &AiHelpSettings::default(), &copy::AI_DISABLED)
        }
        AiCommand::CodeSearch { model, off } => {
            if off || model.is_some() {
                switch_code_meaning(Arc::clone(&store), model).await?;
            }
            let model = code_search_model(store).await?;
            let text = format!("{}\n", code_search_text(model.as_deref()));
            Output::new("ai.code-search", &CodeSearchState { model }, text)
        }
        AiCommand::Models => {
            let (_sender, cancel) = tokio::sync::watch::channel(false);
            let models = list_ai_help_models(store, cancel).await?;
            Output::new("ai.models", &models, models.join("\n"))
        }
        AiCommand::Status => {
            let status = ai_help_status(Arc::clone(&store)).await?;
            let consents = list_ai_help_consents(Arc::clone(&store)).await?;
            let code_search_model = code_search_model(store).await?;
            let text = format!(
                "{}{}\n{}",
                status_text(&status),
                code_search_text(code_search_model.as_deref()),
                consents_text(&consents)
            );
            let report = StatusReport { status: &status, consents: &consents, code_search_model };
            Output::new("ai.status", &report, text)
        }
        AiCommand::Test => {
            let (_sender, cancel) = tokio::sync::watch::channel(false);
            let report = test_ai_help_connection(store, cancel).await?;
            let text = test_text(&report);
            Output::new("ai.test", &report, text)
        }
    }
}
