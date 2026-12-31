use crate::symbols::DOT_SEPARATOR;
use gitvane_core::ai_help::{
    AiHelpConsentClone, AiHelpConsentQuestion, AiHelpRequestDetails, AiHelpTestAnswer,
    AiHelpTestReport, LocalAiHelpProblem,
};
use shared_types::ai_help::{
    AiHelpAnswerFacts, AiHelpConsentState, AiHelpProblem, AiHelpServiceIdentity, MaterialOmission,
    MaterialShortenReason,
};
use shared_types::text_safety::sanitize;

pub const AI_HELP_FIELD_ADDRESS: &str = "Address";
pub const AI_HELP_FIELD_SHARED_MODEL: &str = "Model";
pub const AI_HELP_MODEL_PLACEHOLDER: &str = "model name";
pub const AI_HELP_FIELD_MESSAGE_MODEL: &str = "Commit messages";
pub const AI_HELP_FIELD_EXPLAIN_MODEL: &str = "Explain";
pub const AI_HELP_FIELD_SPLIT_MODEL: &str = "Split";

pub const AI_HELP_FORM_ADDRESS_REQUIRED: &str = "Enter the local service address first";
pub const AI_HELP_FORM_ACCOUNT_REQUIRED: &str = "Choose a connected account first";
pub const AI_HELP_FORM_MODEL_REQUIRED: &str = "Choose a model first";

pub const AI_HELP_SAVE_FAILED: &str = "AI help settings could not be saved";
pub const AI_HELP_ANSWERS_KEPT: &str = "Saved Explain answers were not deleted";
pub const AI_HELP_REVOKE_FAILED: &str = "The consent could not be revoked";
pub const JOB_SAVING_AI_HELP_SETTINGS: &str = "Saving AI help settings";
pub const JOB_REVOKING_AI_HELP_CONSENT: &str = "Revoking AI help consent";

pub const AI_HELP_CHOICE_OFF: &str = "Off";
pub const AI_HELP_CHOICE_LOCAL: &str = "Local model";
pub const AI_HELP_CHOICE_ACCOUNT: &str = "Connected account";
pub const AI_HELP_SERVICE_LABEL: &str = "Service";

pub const AI_HELP_FIND_BUTTON: &str = "Find";
pub const JOB_FINDING_LOCAL_AI_HELP: &str = "Looking for a local model service";
pub const AI_HELP_FIND_FAILED: &str = "A local model service could not be used";
pub const AI_HELP_FIND_NONE_FOUND: &str = "No local model service is running";

pub fn ai_help_search_lines(silent: &[String], problems: &[LocalAiHelpProblem]) -> String {
    problems
        .iter()
        .map(|problem| format!("{}: {}.", problem.address, problem.reason))
        .chain(silent.iter().map(|address| format!("{address}: nothing is running there.")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub const AI_HELP_ACCOUNT_LABEL: &str = "Account";
pub const AI_HELP_ACCOUNT_OPEN_PROVIDERS: &str = "Open model providers";

pub const AI_HELP_ASSIGNMENT_LABEL: &str = "Models";
pub const AI_HELP_ASSIGNMENT_SHARED: &str = "One model for everything";
pub const AI_HELP_ASSIGNMENT_PER_FUNCTION: &str = "One model per function";

pub const AI_HELP_TEST_LABEL: &str = "Connection test";
pub const AI_HELP_TEST_BUTTON: &str = "Test";
pub const JOB_TESTING_AI_HELP: &str = "Testing the AI help connection";
pub const AI_HELP_TEST_FAILED: &str = "The AI help test failed";
pub const AI_HELP_TEST_IDLE: &str = "Not tested";
pub const AI_HELP_TEST_DIRTY: &str = "Save, then test";
pub const AI_HELP_TEST_FAILED_PLACEHOLDER: &str = "Test failed";
const AI_HELP_TEST_PAID_NOTE: &str = "may cost money";
const AI_HELP_TEST_LOCAL_NOTE: &str = "local";

fn ai_help_test_answer(answer: &AiHelpTestAnswer) -> String {
    let elapsed = answer.elapsed_ms;
    match &answer.model {
        Some(model) => format!("{model}, {elapsed} ms"),
        None => format!("{}, {elapsed} ms, unnamed", answer.asked),
    }
}

pub fn ai_help_test_result(report: &AiHelpTestReport) -> String {
    let mut parts = report.answers.iter().map(ai_help_test_answer).collect::<Vec<_>>();
    if report.local {
        parts.push(AI_HELP_TEST_LOCAL_NOTE.to_owned());
    }
    if report.paid {
        parts.push(AI_HELP_TEST_PAID_NOTE.to_owned());
    }
    parts.join(DOT_SEPARATOR)
}

pub const AI_HELP_LOAD_FAILED: &str = "AI help settings could not be read";
pub const AI_HELP_LOAD_FAILED_LINE: &str = "Settings unreadable";
pub const AI_HELP_CONSENT_UNREAD: &str = "Choices unreadable";
pub const JOB_LOADING_AI_HELP: &str = "Reading AI help settings";

pub const AI_HELP_SAVE: &str = "Save";
pub const AI_HELP_SAVED_CHANGED: &str = "Changed elsewhere";

pub const AI_HELP_DESTINATION_OFF: &str = "Nothing is sent";
pub const AI_HELP_DESTINATION_OFF_UNSAVED: &str = "Off after saving";
pub const AI_HELP_ACCOUNT_UNCHOSEN: &str = "No account chosen";
pub const AI_HELP_ACCOUNT_UNAVAILABLE: &str = "Account removed";
pub const AI_HELP_DESTINATION_INVALID: &str = "Invalid local address";
pub const AI_HELP_MODEL_PICK: &str = "Found models";

pub fn ai_help_destination_local(address: &str) -> String {
    format!("To {address}")
}

pub fn ai_help_destination_account(address: &str) -> String {
    format!("To {address}")
}

pub fn ai_help_problem(problem: AiHelpProblem) -> &'static str {
    match problem {
        AiHelpProblem::AccountUnavailable => "Account unavailable",
        AiHelpProblem::AddressNotAllowed => "Address not allowed",
        AiHelpProblem::KeychainUnavailable => "Keychain not opened",
        AiHelpProblem::KeyMissing => "No key stored",
        AiHelpProblem::OpenAiKeysDisabled => "OpenAI keys off",
    }
}

pub fn ai_help_consent_service(address: &str, model: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => format!("{address}, {model}, {account}"),
        None => format!("{address}, {model}, account removed"),
    }
}

pub fn ai_help_consent_subject(directory: &str, service: &str) -> String {
    format!("{directory} ({service})")
}

pub fn ai_help_consent_action(directory: &str, service: &str) -> String {
    format!("Forget AI help consent for {directory} with {service}")
}

const AI_HELP_CONSENT_FOLDER_UNKNOWN: &str = "Folder not known";
pub const AI_HELP_CONSENT_UNREADABLE: &str = "Unreadable, not used";

pub fn ai_help_consent_folder(directory: Option<&str>) -> String {
    match directory {
        Some(directory) => directory.to_owned(),
        None => AI_HELP_CONSENT_FOLDER_UNKNOWN.to_owned(),
    }
}

pub fn ai_help_unreadable_consent_action(directory: &str) -> String {
    format!("Forget the unreadable AI help consent for {directory}")
}

pub const AI_HELP_CONSENT_ALLOWED: &str = "Allowed";
pub const AI_HELP_CONSENT_DECLINED: &str = "Not allowed";

pub fn ai_help_consent_unused(made_for: AiHelpConsentClone) -> Option<&'static str> {
    match made_for {
        AiHelpConsentClone::Current => None,
        AiHelpConsentClone::Earlier => Some("Earlier copy, unused"),
        AiHelpConsentClone::Unreadable => Some("Folder unreadable, unused"),
    }
}

pub const AI_HELP_CONSENT_GROUP_TITLE: &str = "Repository choices";
pub const AI_HELP_CONSENT_EMPTY: &str = "No saved choices";
pub const AI_HELP_REVOKE_TITLE: &str = "Forget AI help consent for";
pub const AI_HELP_REVOKE_WARNING: &str =
    "GitVane asks again before sending this repository's content to this service next time.";
pub const AI_HELP_REVOKE_CONFIRM: &str = "Forget consent";

pub const AI_HELP_CONSENT_MODAL_TITLE: &str = "Send this to AI help?";
pub const AI_HELP_SIZE_MODAL_TITLE: &str = "Send this much?";
pub const AI_HELP_CONSENT_ALREADY_GRANTED: &str =
    "Already allowed for this repository and service; only the size needs a look.";
pub const AI_HELP_CONSENT_ALLOW: &str = "Allow";
pub const AI_HELP_CONSENT_NOT_NOW: &str = "Not now";
pub const AI_HELP_CONSENT_INCLUDED_TITLE: &str = "Sent:";
pub const AI_HELP_CONSENT_LEFT_OUT_TITLE: &str = "Left out:";
pub const AI_HELP_CONSENT_NAMED_ONLY_TITLE: &str = "Only the name is sent:";
pub const AI_HELP_CONSENT_SHORTENED_TITLE: &str = "Shortened:";

const AI_HELP_CONSENT_NO_ACCOUNT: &str = "Account: none";

pub fn ai_help_consent_request_lines(details: &AiHelpRequestDetails) -> [String; 4] {
    let AiHelpRequestDetails { service, model, repository_directory, function, .. } = details;
    let allowed = service.models.models_within(function.consent_scope().granted_with());
    let asks_consent = matches!(details.consent, AiHelpConsentState::NeedsConsent);
    let models = if asks_consent && allowed.len() > 1 {
        format!("Models this allows: {} (this request uses {model})", allowed.join(", "))
    } else {
        format!("Model: {model}")
    };
    consent_lines(repository_directory, service, models)
}

pub fn code_meaning_consent_lines(question: &AiHelpConsentQuestion) -> [String; 4] {
    let service = question.service();
    let models = format!("Model: {}", service.models.distinct_models().join(", "));
    consent_lines(question.repository_directory(), service, models)
}

fn consent_lines(
    repository_directory: &str,
    service: &AiHelpServiceIdentity,
    models: String,
) -> [String; 4] {
    [
        format!("Repository: {repository_directory}"),
        format!("Address: {}", service.address),
        models,
        match &service.account {
            Some(account) => format!("Account: {}", account.label),
            None => AI_HELP_CONSENT_NO_ACCOUNT.to_owned(),
        },
    ]
}

pub fn ai_help_consent_size_line(request_bytes: usize, estimated_tokens: usize) -> String {
    let kilobytes = request_bytes as f64 / 1024.0;
    format!("{kilobytes:.1} KB, about {estimated_tokens} estimated tokens")
}

pub fn ai_help_consent_omitted_line(path: &str, reason: &MaterialOmission) -> String {
    format!("{path} ({reason})")
}

pub fn ai_help_consent_shortened_line(path: &str, reason: MaterialShortenReason) -> String {
    format!("{path} ({reason})")
}

pub const AI_HELP_PAID_USE_UNSAVED: &str =
    "The paid request was not recorded; GitVane shows the size again next time";
const AI_HELP_ANSWER_CUT_OFF: &str = "The answer was cut off before it finished";
const AI_HELP_ANSWER_NOTE_FILES: usize = 12;

fn ai_help_answer_counts(facts: &AiHelpAnswerFacts) -> Vec<String> {
    [
        (facts.omitted.len(), "left out"),
        (facts.shortened.len(), "shortened"),
        (facts.named_only.len(), "by name only"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| {
        let files = if count == 1 { "file" } else { "files" };
        format!("{count} {files} {what}")
    })
    .collect()
}

pub fn ai_help_answer_note(facts: &AiHelpAnswerFacts) -> Option<(String, String)> {
    let cut_off = facts.cut_off.then(|| AI_HELP_ANSWER_CUT_OFF.to_owned());
    let summary: Vec<String> =
        cut_off.clone().into_iter().chain(ai_help_answer_counts(facts)).collect();
    let omitted =
        facts.omitted.iter().map(|entry| ai_help_consent_omitted_line(&entry.path, &entry.reason));
    let shortened = facts
        .shortened
        .iter()
        .map(|entry| ai_help_consent_shortened_line(&entry.path, entry.reason));
    let named_only = facts.named_only.iter().map(|path| format!("{path} (only the name was sent)"));
    let files: Vec<String> =
        omitted.chain(shortened).chain(named_only).map(|line| sanitize(&line)).collect();
    let unlisted = files.len().saturating_sub(AI_HELP_ANSWER_NOTE_FILES);
    let full: Vec<String> = cut_off
        .into_iter()
        .chain(files.into_iter().take(AI_HELP_ANSWER_NOTE_FILES))
        .chain((unlisted > 0).then(|| format!("and {unlisted} more")))
        .collect();
    (!summary.is_empty()).then(|| (summary.join(", "), full.join("\n")))
}
pub const AI_HELP_OFF_DETAIL: &str = "AI help is off. Turn it on in Settings > AI help.";
pub const AI_HELP_CONSENT_DETAIL: &str = "This address, model and account need your consent for this repository. Start again to be asked.";
pub const CODE_MEANING_GROUP: &str = "Code search";
pub const CODE_MEANING_LABEL: &str = "Search code by meaning";
pub const CODE_MEANING_OFF: &str = "Off";
pub const CODE_MEANING_CHECKING: &str = "Checking";
pub const JOB_SWITCHING_CODE_MEANING: &str = "Setting up search by meaning";
pub const JOB_LISTING_CODE_MEANING_MODELS: &str = "Reading the models of the service";
pub const CODE_MEANING_LIST_FAILED: &str = "The models of the service could not be read";
pub const CODE_MEANING_FAILED: &str = "Search by meaning could not be switched";

pub fn code_meaning_on(model: &str) -> String {
    format!("On: {model}")
}
