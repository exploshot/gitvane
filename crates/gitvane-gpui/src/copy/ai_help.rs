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
use texts::ai_help::{left_out, shortened};

pub fn ai_help_search_lines(silent: &[String], problems: &[LocalAiHelpProblem]) -> String {
    problems
        .iter()
        .map(|problem| format!("{}: {}.", problem.address, problem.reason))
        .chain(silent.iter().map(super::ai_help_silent))
        .collect::<Vec<_>>()
        .join(" ")
}

fn ai_help_test_answer(answer: &AiHelpTestAnswer) -> String {
    let elapsed = answer.elapsed_ms;
    match &answer.model {
        Some(model) => format!("{model}, {elapsed} ms"),
        None => super::ai_help_test_unnamed(&answer.asked, elapsed),
    }
}

pub fn ai_help_test_result(report: &AiHelpTestReport) -> String {
    let mut parts = report.answers.iter().map(ai_help_test_answer).collect::<Vec<_>>();
    if report.local {
        parts.push(super::AI_HELP_TEST_LOCAL_NOTE.as_str().to_owned());
    }
    if report.paid {
        parts.push(super::AI_HELP_TEST_PAID_NOTE.as_str().to_owned());
    }
    parts.join(DOT_SEPARATOR)
}

pub fn ai_help_problem(problem: AiHelpProblem) -> &'static str {
    match problem {
        AiHelpProblem::AccountUnavailable => super::COMMON_ACCOUNT_UNAVAILABLE.as_str(),
        AiHelpProblem::AddressNotAllowed => super::AI_HELP_PROBLEM_ADDRESS.as_str(),
        AiHelpProblem::KeychainUnavailable => super::AI_HELP_PROBLEM_KEYCHAIN.as_str(),
        AiHelpProblem::KeyMissing => super::COMMON_NO_KEY_STORED.as_str(),
        AiHelpProblem::OpenAiKeysDisabled => super::AI_HELP_PROBLEM_OPENAI.as_str(),
    }
}

pub fn ai_help_consent_service(address: &str, model: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => format!("{address}, {model}, {account}"),
        None => super::ai_help_account_removed(address, model),
    }
}

pub fn ai_help_consent_subject(directory: &str, service: &str) -> String {
    format!("{directory} ({service})")
}

pub fn ai_help_consent_folder(directory: Option<&str>) -> String {
    match directory {
        Some(directory) => directory.to_owned(),
        None => super::AI_HELP_CONSENT_FOLDER_UNKNOWN.as_str().to_owned(),
    }
}

pub fn ai_help_consent_unused(made_for: AiHelpConsentClone) -> Option<&'static str> {
    match made_for {
        AiHelpConsentClone::Current => None,
        AiHelpConsentClone::Earlier => Some(super::AI_HELP_COPY_EARLIER.as_str()),
        AiHelpConsentClone::Unreadable => Some(super::AI_HELP_COPY_UNREADABLE.as_str()),
    }
}

pub fn ai_help_consent_request_lines(details: &AiHelpRequestDetails) -> [String; 4] {
    let AiHelpRequestDetails { service, model, repository_directory, function, .. } = details;
    let allowed = service.models.models_within(function.consent_scope().granted_with());
    let asks_consent = matches!(details.consent, AiHelpConsentState::NeedsConsent);
    let models = if asks_consent && allowed.len() > 1 {
        super::ai_help_models_allowed(allowed.join(", "), model)
    } else {
        super::ai_help_model_line(model)
    };
    consent_lines(repository_directory, service, models)
}

pub fn ai_help_consent_size_line(request_bytes: usize, estimated_tokens: usize) -> String {
    let kilobytes = request_bytes as f64 / 1024.0;
    super::ai_help_request_size(super::decimal(kilobytes, 1), estimated_tokens)
}

pub fn ai_help_consent_omitted_line(path: &str, reason: &MaterialOmission) -> String {
    format!("{path} ({})", left_out(reason))
}

pub fn ai_help_consent_shortened_line(path: &str, reason: MaterialShortenReason) -> String {
    format!("{path} ({})", shortened(reason))
}

const AI_HELP_ANSWER_NOTE_FILES: usize = 12;

fn ai_help_answer_counts(facts: &AiHelpAnswerFacts) -> Vec<String> {
    let omitted = facts.omitted.len();
    let shortened = facts.shortened.len();
    let named = facts.named_only.len();
    [
        (omitted > 0).then(|| super::ai_help_files_left_out(omitted)),
        (shortened > 0).then(|| super::ai_help_files_shortened(shortened)),
        (named > 0).then(|| super::ai_help_files_named(named)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn ai_help_answer_note(facts: &AiHelpAnswerFacts) -> Option<(String, String)> {
    let cut_off = facts.cut_off.then(|| super::AI_HELP_ANSWER_CUT_OFF.as_str().to_owned());
    let summary: Vec<String> =
        cut_off.clone().into_iter().chain(ai_help_answer_counts(facts)).collect();
    let omitted =
        facts.omitted.iter().map(|entry| ai_help_consent_omitted_line(&entry.path, &entry.reason));
    let shortened = facts
        .shortened
        .iter()
        .map(|entry| ai_help_consent_shortened_line(&entry.path, entry.reason));
    let named_only = facts.named_only.iter().map(super::ai_help_only_name);
    let files: Vec<String> =
        omitted.chain(shortened).chain(named_only).map(|line| sanitize(&line)).collect();
    let unlisted = files.len().saturating_sub(AI_HELP_ANSWER_NOTE_FILES);
    let full: Vec<String> = cut_off
        .into_iter()
        .chain(files.into_iter().take(AI_HELP_ANSWER_NOTE_FILES))
        .chain((unlisted > 0).then(|| super::common_and_more(unlisted)))
        .collect();
    (!summary.is_empty()).then(|| (summary.join(", "), full.join("\n")))
}
pub fn code_meaning_consent_lines(question: &AiHelpConsentQuestion) -> [String; 4] {
    let service = question.service();
    let models = super::ai_help_model_line(service.models.distinct_models().join(", "));
    consent_lines(question.repository_directory(), service, models)
}
fn consent_lines(
    repository_directory: &str,
    service: &AiHelpServiceIdentity,
    models: String,
) -> [String; 4] {
    [
        super::ai_help_repository_line(repository_directory),
        super::ai_help_address_line(&service.address),
        models,
        match &service.account {
            Some(account) => super::ai_help_account_line(&account.label),
            None => super::AI_HELP_CONSENT_NO_ACCOUNT.as_str().to_owned(),
        },
    ]
}
