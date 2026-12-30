use super::DOT_SEPARATOR;
use gitvane_core::vm_sign_in::SignInStep;
use shared_types::account_registry::{AccountProfile, AccountToolKind, RunSpendingLimit};

pub const MODEL_CLAUDE_NAME: &str = "Claude Code";
pub const MODEL_CODEX_NAME: &str = "Codex";
pub const MODEL_ANTIGRAVITY_NAME: &str = "Antigravity";
pub const MODEL_ANTIGRAVITY_READY: &str = "Downloaded";
pub const MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED: &str = "Not downloaded";
pub const MODEL_ANTIGRAVITY_STARTING: &str = "Starting";
pub const MODEL_ANTIGRAVITY_PREPARING: &str = "Preparing image";
pub const MODEL_ANTIGRAVITY_MACHINE: &str = "Starting VM";
pub const MODEL_ANTIGRAVITY_ADDRESS: &str = "Waiting for address";

pub fn antigravity_step(step: Option<SignInStep>) -> &'static str {
    match step {
        None => MODEL_ANTIGRAVITY_STARTING,
        Some(SignInStep::GuestImage) => MODEL_ANTIGRAVITY_PREPARING,
        Some(SignInStep::VirtualMachine) => MODEL_ANTIGRAVITY_MACHINE,
        Some(SignInStep::Address) => MODEL_ANTIGRAVITY_ADDRESS,
    }
}
pub const MODEL_SIGN_INS_REMOVED: &str = "Sign in again for runs in the virtual machine";
pub const MODEL_SIGN_INS_NOT_REMOVED: &str = "Could not delete earlier copies of a sign-in";
pub const MODEL_ANTIGRAVITY_WAITING: &str = "Waiting for code";
pub const MODEL_ANTIGRAVITY_DOWNLOAD: &str = "Download Antigravity";
pub const MODEL_ANTIGRAVITY_LAUNCHER_REQUIRED: &str = "Guest part missing";
pub const MODEL_ANTIGRAVITY_DOWNLOAD_LAUNCHER: &str = "Download GitVane's guest part";
pub const MODEL_ANTIGRAVITY_TERMS: &str = "Read Google's terms";
pub const MODEL_ANTIGRAVITY_TERMS_TITLE: &str = "Use Antigravity?";
pub const MODEL_ANTIGRAVITY_TERMS_CONFIRM: &str = "Accept and sign in";
pub const SIGN_IN_DEVICE_WAITING: &str = "Waiting for OpenAI";
pub const SIGN_IN_DEVICE_PENDING: &str = "Waiting for the code…";
pub const SIGN_IN_REOPEN: &str = "Open the page again";
pub const SIGN_IN_SEND: &str = "Sign in";
pub const SIGN_IN_RESTART: &str = "Start again";
pub const SIGN_IN_CHECKING: &str = "Checking the code…";
pub const SIGN_IN_ENDED: &str = "This sign-in has ended.";
pub const SIGN_IN_CHOOSE_PLAN: &str = "Choose the plan to sign in with.";
pub const SIGN_IN_HIDDEN_CODE: &str = "••••••••••••";

pub fn sign_in_title(tool: AccountToolKind) -> String {
    format!("Sign in to {}", tool_name(tool))
}

pub fn sign_in_sentence(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => {
            "Sign in on Anthropic's page, then paste the code it shows here."
        }
        AccountToolKind::Codex => "Type this code on OpenAI's page.",
        AccountToolKind::Antigravity => {
            "Sign in on Google's page, then paste the code it shows here."
        }
    }
}

pub fn sign_in_code_field(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => "Code from Anthropic",
        AccountToolKind::Codex => "Code from OpenAI",
        AccountToolKind::Antigravity => "Code from Google",
    }
}

pub fn sign_in_done(tool: AccountToolKind) -> String {
    format!("{} is connected", tool_name(tool))
}

pub fn sign_in_plan(number: usize, name: &str) -> String {
    if name.is_empty() { format!("Plan {number}") } else { name.to_owned() }
}

pub fn sign_in_minutes_left(minutes: u64) -> String {
    match minutes {
        0 => "The time for the code is up".to_owned(),
        1 => "About 1 minute left".to_owned(),
        _ => format!("About {minutes} minutes left"),
    }
}
pub const MODEL_ANTIGRAVITY_SIGN_OUT: &str = "Sign out on this computer";
pub const MODEL_ANTIGRAVITY_REMOVE_ACCESS: &str = "Remove access at Google";
pub const MODEL_ANTIGRAVITY_DOWNLOAD_FAILED: &str = "Could not download Antigravity";
pub const MODEL_ANTIGRAVITY_SIGN_OUT_FAILED: &str = "Could not sign out of Antigravity";
pub const MODEL_ANTIGRAVITY_CODE_FAILED: &str = "The code could not be sent";
pub const MODEL_LINK_FAILED: &str = "The page could not be opened";
pub const JOB_DOWNLOADING_ANTIGRAVITY: &str = "Downloading Antigravity from Google";
pub const JOB_SIGNING_OUT_ANTIGRAVITY: &str = "Signing out of Antigravity";
pub const MODEL_CLAUDE_INSTALL: &str = "npm install -g @anthropic-ai/claude-code";
pub const MODEL_CODEX_INSTALL: &str = "npm install -g @openai/codex";
pub const MODEL_ADD_ACCOUNT: &str = "Add account";
pub const MODEL_NOT_AVAILABLE: &str = "Not available";
pub const MODEL_REASON_SIGN_IN_FIRST: &str = "Finish the running sign-in first";
pub const MODEL_NO_ACCOUNT: &str = "No account yet";
pub const MODEL_ACTION_CANCEL: &str = "Cancel sign-in";
pub const MODEL_ACTION_OPEN_SIGN_IN: &str = "Open sign-in page";
pub const MODEL_ACTION_COPY_INSTALL: &str = "Copy install command";
pub const MODEL_ACTION_COPY_LOGIN: &str = "Copy terminal sign-in command";
pub const MODEL_ACTION_SIGN_IN: &str = "Sign in";
pub const MODEL_ACTION_SIGN_IN_AGAIN_HERE: &str = "Sign in again on this computer";
pub const MODEL_ACTION_SIGN_IN_AGAIN_MACHINE: &str = "Sign in again for the virtual machine";
pub const MODEL_ACTION_ADD_SIGN_IN: &str = "Add another sign-in";
pub const MODEL_THIS_COMPUTER: &str = "This computer";
pub const MODEL_VIRTUAL_MACHINE: &str = "Virtual machine";
pub const MODEL_NOT_SIGNED_IN: &str = "Not signed in";
pub const RUN_SIGN_INS_IN_USE: &str = "Sign-ins in use";
pub const RUN_ADD_SIGN_IN: &str = "Add sign-in";
pub const MODEL_SIGN_INS_FULL_GROUP: &str = "model-sign-ins-full";
pub const LIMIT_GROUP: &str = "model-account-limit";
pub const LIMIT_REACHED: &str = "A run is waiting at a usage limit";
pub const LIMIT_TURN_ON: &str = "Turn on";

pub fn model_vm_sign_ins(count: usize) -> String {
    match count {
        0 => MODEL_NOT_SIGNED_IN.to_owned(),
        1 => "1 sign-in".to_owned(),
        count => format!("{count} sign-ins"),
    }
}

pub fn model_install_action(tool: &str) -> String {
    format!("{tool}: {MODEL_ACTION_COPY_INSTALL}")
}

pub fn sign_ins_in_use(label: &str) -> String {
    format!("All sign-ins of {label} are in use. A run is waiting.")
}
pub const MODEL_MENU_LABEL: &str = "Account actions";
pub const MODEL_REASON_CLI_MISSING: &str = "Set up this agent first";
pub const MODEL_REASON_FIRST: &str = "Already first";
pub const MODEL_REASON_LAST: &str = "Already last";
pub const MODEL_ACTION_RENAME: &str = "Rename";
pub const MODEL_ACTION_MOVE_UP: &str = "Move up";
pub const MODEL_ACTION_MOVE_DOWN: &str = "Move down";
pub const MODEL_ACTION_FEWER_RUNS: &str = "Fewer parallel runs";
pub const MODEL_ACTION_MORE_RUNS: &str = "More parallel runs";
pub const MODEL_WAITING: &str = "Waiting for browser";
pub const MODEL_TERMINAL_WAITING: &str = "Waiting for terminal";
pub const MODEL_CLI_CHECK_FAILED: &str = "Check failed";
pub const MODEL_CLI_FOUND: &str = "Installed";
pub const MODEL_CLI_MISSING: &str = "Not installed";
pub const MODEL_RUNNING: &str = "running";
pub const MODEL_COOLING: &str = "Cooling until";
pub const MODEL_KEY_REFUSED: &str = "Key refused";
pub const MODEL_PARALLEL: &str = "parallel";
pub const MODEL_TERMINAL_COMMAND: &str = "Terminal command";
pub const MODEL_LANE_SUBSCRIPTION: &str = "Subscription";
pub const MODEL_LANE_API_KEY: &str = "API key";
pub const MODEL_LANE_LOCAL: &str = "Local, no runs";
pub const MODEL_LANE_CLAUDE: &str = "Claude API key";
pub const MODEL_LANE_OPENROUTER: &str = "OpenRouter";
pub const MODEL_LANE_COMPATIBLE: &str = "Other OpenAI-style service";
pub const MODEL_LANE_OPENAI: &str = "OpenAI API key (experimental)";
pub const MODEL_KEY_NOT_STORED: &str = "No key stored";
pub const MODEL_EXPERIMENTAL_OFF: &str = "Off";
pub const MODEL_AUTOMATIC: &str = "Automatic";
pub const MODEL_ONLY_CHOSEN: &str = "Manual";
pub const MODEL_ACTION_TEST_KEY: &str = "Test key";
pub const MODEL_ACTION_REPLACE_KEY: &str = "Replace key";
pub const MODEL_ACTION_AUTOMATIC: &str = "Use when subscriptions are at their limit or busy";
pub const MODEL_ACTION_ONLY_CHOSEN: &str = "Use only when chosen for a run";
pub const MODEL_ACTION_LIMIT: &str = "Spending limit per run";
pub const MODEL_LIMIT_SUBMIT: &str = "Save limit";
pub const MODEL_FIELD_LIMIT_USD: &str = "US dollars per run";
pub const MODEL_FIELD_LIMIT_TOKENS: &str = "Tokens per run";
pub const MODEL_FIELD_LIMIT_PLACEHOLDER: &str = "Limit";
pub const MODEL_FORM_LIMIT_INVALID: &str = "The spending limit is not usable";
pub const MODEL_LIMIT_USD_HELP: &str = "A run ends when the cost the service reports reaches this \
    limit. The request that crosses it still finishes.";
pub const MODEL_LIMIT_TOKENS_HELP: &str = "No cost is reported, so a run ends at this many tokens; cache reads count a tenth. The request that crosses it still finishes.";
pub const MODEL_KEY_KEPT: &str = "The API key could not be deleted";
pub const MODEL_LOGIN_EMAIL_UNREADABLE: &str = "The signed-in account email could not be read";
pub const MODEL_COOLING_INVALID: &str = "The cooling time is out of range";
pub const JOB_MODEL_SIGNING_IN: &str = "Signing in to a model provider";
pub const JOB_CANCELLING_MODEL_SIGN_IN: &str = "Cancelling model provider sign-in";
pub const JOB_ADDING_MODEL: &str = "Adding model connection";
pub const JOB_REPLACING_MODEL_KEY: &str = "Replacing an API key";
pub const JOB_TESTING_MODEL_KEY: &str = "Testing an API key";
pub const MODEL_KEY_TEST_FAILED: &str = "The API key is stored, but the test failed";
pub const MODEL_LOGIN_GROUP: &str = "settings-model-login";
pub const MODEL_LOGIN_FAILED: &str = "Could not sign in. Try again or sign in from a terminal.";
pub const MODEL_ANTIGRAVITY_LOGIN_FAILED: &str =
    "Could not sign in to Antigravity. Read the reason, then connect again.";
pub const MODEL_VM_LOGIN_FAILED: &str =
    "Could not sign in for the virtual machine. Read the reason, then try again.";
pub const MODEL_LOGIN_PAGE_NOT_OPENED: &str = "The sign-in page did not open";
pub const MODEL_LOGIN_POLL_FAILED: &str = "Could not read the sign-in status";
pub const MODEL_LOGIN_CANCEL_FAILED: &str = "Could not cancel the sign-in";
pub const MODEL_LOGIN_UNAVAILABLE: &str = "The CLI for this provider is not installed";
pub const MODEL_FORM_GROUP: &str = "settings-model-form";
pub const MODEL_FORM_INCOMPLETE: &str = "The connection is incomplete";
pub const MODEL_FORM_ENDPOINT_INVALID: &str = "The service address is not usable";
pub const MODEL_ADD_TITLE: &str = "Use your own API key";
pub const MODEL_RENAME_TITLE: &str = "Rename account";
pub const MODEL_ADD_SUBMIT: &str = "Add connection";
pub const MODEL_RENAME_SUBMIT: &str = "Save label";
pub const MODEL_REMOVE_TITLE: &str = "Remove this connection?";
pub const MODEL_REMOVE_WARNING: &str = "Also deletes its API key from the system keychain or its Antigravity sign-in. A Claude Code or Codex sign-in and files remain.";
pub const MODEL_REMOVE_CONFIRM: &str = "Confirm removal";
pub const MODEL_FIELD_LABEL: &str = "Account label";
pub const MODEL_FIELD_LABEL_PLACEHOLDER: &str = "Label";
pub const MODEL_FIELD_KEY: &str = "API key";
pub const MODEL_FIELD_KEY_PLACEHOLDER: &str = "Paste the API key";
pub const MODEL_FIELD_ENDPOINT: &str = "Service address";
pub const MODEL_FIELD_ENDPOINT_PLACEHOLDER: &str = "https://api.example.com/v1";
pub const MODEL_FIELD_MODEL: &str = "Model";
pub const MODEL_FIELD_MODEL_PLACEHOLDER: &str = "Model name at the service";
pub const MODEL_FIELD_LANE: &str = "Connection type";
pub const MODEL_FIELD_CONCURRENCY: &str = "Max parallel runs";
pub const MODEL_ENDPOINT_HELP: &str = "A public https:// address with the OpenAI Responses API. A model on this computer cannot be reached from a microVM agent.";

pub fn tool_name(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => MODEL_CLAUDE_NAME,
        AccountToolKind::Codex => MODEL_CODEX_NAME,
        AccountToolKind::Antigravity => MODEL_ANTIGRAVITY_NAME,
    }
}

pub const RUN_ACCOUNT_LABEL: &str = "Account";
pub const RUN_ACCOUNT_AUTOMATIC: &str = "Automatic";
pub const RUN_ACCOUNT_MISSING: &str = "Account not available";
const RUN_ACCOUNT_PAID_BY_KEY: &str = "paid by key";

pub fn run_account_name(account: &AccountProfile, unavailable: Option<&'static str>) -> String {
    let tool = tool_name(account.tool);
    let mut parts = vec![account.label.as_str()];
    parts.extend((account.label != tool).then_some(tool));
    parts.extend(account.paid_by_key().then_some(RUN_ACCOUNT_PAID_BY_KEY));
    parts.extend(unavailable);
    parts.join(DOT_SEPARATOR)
}

pub fn model_run_limit(limit: RunSpendingLimit) -> String {
    format!("at most {limit} per run")
}

pub fn model_cooling(time: &str, estimated: bool) -> String {
    if estimated { format!("{MODEL_COOLING} ~{time}") } else { format!("{MODEL_COOLING} {time}") }
}

pub fn model_capacity(free: usize) -> String {
    match free {
        0 => "No free slot".to_owned(),
        1 => "1 free slot".to_owned(),
        free => format!("{free} free slots"),
    }
}

pub fn model_count(count: usize, noun: &str) -> String {
    format!("{count} {noun}")
}
