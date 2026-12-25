use gitvane_core::ai_help::AiHelpTestReport;
use shared_types::ai_help::AiHelpProblem;

pub const AI_HELP_PAGE_DESCRIPTION: &str = "Choose where AI help for commit messages, explain and split runs. Nothing is sent anywhere until you choose a service and it stays off until you do.";

pub const AI_HELP_FIELD_ADDRESS: &str = "Address";
pub const AI_HELP_ADDRESS_PLACEHOLDER: &str = "http://localhost:11434/v1";
pub const AI_HELP_FIELD_SHARED_MODEL: &str = "Model";
pub const AI_HELP_MODEL_PLACEHOLDER: &str = "model name";
pub const AI_HELP_FIELD_MESSAGE_MODEL: &str = "Commit messages";
pub const AI_HELP_FIELD_EXPLAIN_MODEL: &str = "Explain";
pub const AI_HELP_FIELD_SPLIT_MODEL: &str = "Split";

pub const AI_HELP_FORM_ADDRESS_REQUIRED: &str = "Enter the local service address first";
pub const AI_HELP_FORM_ACCOUNT_REQUIRED: &str = "Choose a connected account first";
pub const AI_HELP_FORM_MODEL_REQUIRED: &str = "Choose a model first";

pub const AI_HELP_SAVE_FAILED: &str = "AI help settings could not be saved";
pub const AI_HELP_REVOKE_FAILED: &str = "The consent could not be revoked";
pub const JOB_SAVING_AI_HELP_SETTINGS: &str = "Saving AI help settings";
pub const JOB_REVOKING_AI_HELP_CONSENT: &str = "Revoking AI help consent";

pub const AI_HELP_CHOICE_OFF: &str = "Off";
pub const AI_HELP_CHOICE_LOCAL: &str = "Local model";
pub const AI_HELP_CHOICE_ACCOUNT: &str = "Connected account";
pub const AI_HELP_SERVICE_LABEL: &str = "Service";

pub const AI_HELP_FIND_BUTTON: &str = "Find";
pub const AI_HELP_FIND_GROUP: &str = "ai-help-find";
pub const JOB_FINDING_LOCAL_AI_HELP: &str = "Looking for a local model service";
pub const AI_HELP_FIND_FAILED: &str = "No local model service could be found";
pub const AI_HELP_FIND_NONE_FOUND: &str = "No local model service answered on this computer.";

pub const AI_HELP_ACCOUNT_LABEL: &str = "Account";
pub const AI_HELP_ACCOUNT_OPEN_PROVIDERS: &str = "Open model providers";

pub const AI_HELP_ASSIGNMENT_LABEL: &str = "Models";
pub const AI_HELP_ASSIGNMENT_SHARED: &str = "One model for everything";
pub const AI_HELP_ASSIGNMENT_PER_FUNCTION: &str = "One model per function";

pub const AI_HELP_TEST_BUTTON: &str = "Test";
pub const AI_HELP_TEST_GROUP: &str = "ai-help-test";
pub const JOB_TESTING_AI_HELP: &str = "Testing the AI help connection";
pub const AI_HELP_TEST_FAILED: &str = "The AI help test failed";
pub const AI_HELP_TEST_IDLE: &str = "Not tested yet.";
pub const AI_HELP_TEST_DIRTY: &str = "Save your changes, then test.";
pub const AI_HELP_TEST_FAILED_PLACEHOLDER: &str =
    "The test failed; see the message centre for what went wrong.";
const AI_HELP_TEST_PAID_NOTE: &str = "May cost money.";
const AI_HELP_TEST_LOCAL_NOTE: &str = "It went to a service on this computer.";

pub fn ai_help_test_result(report: &AiHelpTestReport) -> String {
    let mut parts = report
        .answers
        .iter()
        .map(|answer| format!("{} answered in {} ms.", answer.model, answer.elapsed_ms))
        .collect::<Vec<_>>();
    if report.local {
        parts.push(AI_HELP_TEST_LOCAL_NOTE.to_owned());
    }
    if report.paid {
        parts.push(AI_HELP_TEST_PAID_NOTE.to_owned());
    }
    parts.join(" ")
}

pub const AI_HELP_LOAD_GROUP: &str = "ai-help-load";
pub const AI_HELP_LOAD_FAILED: &str = "AI help settings could not be read";
pub const AI_HELP_LOAD_FAILED_LINE: &str =
    "The saved settings could not be read. You can still save Off.";
pub const AI_HELP_CONSENT_UNREAD: &str = "The saved repository choices could not be read.";
pub const JOB_LOADING_AI_HELP: &str = "Reading AI help settings";

pub const AI_HELP_SAVE: &str = "Save";
pub const AI_HELP_UNSAVED: &str = "Unsaved changes";
pub const AI_HELP_SAVED_CHANGED: &str =
    "Changed in another window. Save will overwrite those settings.";

pub const AI_HELP_DESTINATION_OFF: &str = "AI help is off; nothing is sent anywhere.";
pub const AI_HELP_ACCOUNT_UNCHOSEN: &str = "No account chosen";
pub const AI_HELP_ACCOUNT_UNAVAILABLE: &str = "The saved account is no longer available";
pub const AI_HELP_DESTINATION_INVALID: &str = "Enter a valid address on this computer.";
pub const AI_HELP_MODEL_PICK: &str = "Found models";

pub fn ai_help_destination_local(address: &str) -> String {
    format!("Requests go to {address}, a service on this computer.")
}

pub fn ai_help_destination_account(address: &str) -> String {
    format!("Requests go to {address}.")
}

pub fn ai_help_problem(problem: AiHelpProblem) -> &'static str {
    match problem {
        AiHelpProblem::AccountUnavailable => {
            "The saved account is missing, disabled or does not fit AI help."
        }
        AiHelpProblem::AddressNotAllowed => "The saved address is not allowed.",
        AiHelpProblem::KeychainUnavailable => {
            "The system keychain did not open, so the key of the saved account cannot be read."
        }
        AiHelpProblem::KeyMissing => "No key is stored for the saved account.",
        AiHelpProblem::OpenAiKeysDisabled => {
            "OpenAI API keys are switched off, so the saved account cannot be used."
        }
    }
}

const AI_HELP_CONSENT_ACCOUNT_GONE: &str = "account removed";

pub fn ai_help_consent_service(address: &str, model: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => format!("{address}, {model}, {account}"),
        None => format!("{address}, {model}, {AI_HELP_CONSENT_ACCOUNT_GONE}"),
    }
}

pub fn ai_help_consent_subject(directory: &str, service: &str) -> String {
    format!("{directory} ({service})")
}

pub fn ai_help_consent_action(directory: &str, service: &str) -> String {
    format!("Forget AI help consent for {directory} with {service}")
}

pub const AI_HELP_CONSENT_ALLOWED: &str = "Allowed";
pub const AI_HELP_CONSENT_DECLINED: &str = "Not allowed";
pub const AI_HELP_CONSENT_GROUP_TITLE: &str = "Repository choices";
pub const AI_HELP_CONSENT_EMPTY: &str = "No repository choices have been saved yet.";
pub const AI_HELP_REVOKE_TITLE: &str = "Forget AI help consent for";
pub const AI_HELP_REVOKE_WARNING: &str =
    "GitVane asks again before sending this repository's content to this service next time.";
pub const AI_HELP_REVOKE_CONFIRM: &str = "Forget consent";
