use shared_types::account_registry::AccountToolKind;

pub const MODEL_CLAUDE_NAME: &str = "Claude Code";
pub const MODEL_CODEX_NAME: &str = "Codex";
pub const MODEL_ANTIGRAVITY_NAME: &str = "Antigravity";
pub const MODEL_CLAUDE_DESCRIPTION: &str = "Use your Claude Pro or Max subscription";
pub const MODEL_CODEX_DESCRIPTION: &str = "Use your ChatGPT subscription";
pub const MODEL_ANTIGRAVITY_DESCRIPTION: &str =
    "Use your Google account; what you can use depends on its plan";
pub const MODEL_ANTIGRAVITY_READY: &str = "Downloaded";
pub const MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED: &str = "Not downloaded yet";
pub const MODEL_ANTIGRAVITY_IMAGE_OUTDATED: &str = "Needs the newer guest image";
pub const MODEL_ANTIGRAVITY_STARTING: &str = "Starting the sign-in";
pub const MODEL_ANTIGRAVITY_WAITING: &str = "Open the Google page, then paste the code it shows";
pub const MODEL_ANTIGRAVITY_DOWNLOAD: &str = "Download Antigravity from Google (about 130 MB)";
pub const MODEL_ANTIGRAVITY_TERMS: &str = "Read Google's terms";
pub const MODEL_ANTIGRAVITY_OPEN: &str = "Open the Google page";
pub const MODEL_ANTIGRAVITY_ENTER_CODE: &str = "Paste code";
pub const MODEL_ANTIGRAVITY_SEND_CODE: &str = "Send code";
pub const MODEL_ANTIGRAVITY_CODE: &str = "Code from Google";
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
pub const MODEL_INSTALL_GUIDANCE: &str = "Install the CLI, then refresh this page.";
pub const MODEL_SEPARATOR: &str = " · ";
pub const MODEL_ACTION_CONNECT: &str = "Connect";
pub const MODEL_ACTION_CANCEL: &str = "Cancel sign-in";
pub const MODEL_ACTION_COPY_INSTALL: &str = "Copy install command";
pub const MODEL_ACTION_COPY_LOGIN: &str = "Copy terminal sign-in command";
pub const MODEL_ACTION_SIGN_IN: &str = "Sign in";
pub const MODEL_ACTION_SIGN_IN_AGAIN: &str = "Sign in again";
pub const MODEL_MENU_LABEL: &str = "Account actions";
pub const MODEL_REASON_CLI_MISSING: &str = "Set up this agent first";
pub const MODEL_REASON_FIRST: &str = "Already first";
pub const MODEL_REASON_LAST: &str = "Already last";
pub const MODEL_ACTION_RENAME: &str = "Rename";
pub const MODEL_ACTION_MOVE_UP: &str = "Move up";
pub const MODEL_ACTION_MOVE_DOWN: &str = "Move down";
pub const MODEL_ACTION_FEWER_RUNS: &str = "Fewer parallel runs";
pub const MODEL_ACTION_MORE_RUNS: &str = "More parallel runs";
pub const MODEL_WAITING: &str = "Waiting for browser sign-in";
pub const MODEL_TERMINAL_WAITING: &str = "Finish signing in from a terminal";
pub const MODEL_SIGNING_IN: &str = "Signing in";
pub const MODEL_CLI_FOUND: &str = "CLI found";
pub const MODEL_CLI_MISSING: &str = "CLI not found";
pub const MODEL_RUNNING: &str = "running";
pub const MODEL_COOLING: &str = "Cooling down until";
pub const MODEL_COOLING_ESTIMATED: &str = "estimated";
pub const MODEL_PARALLEL: &str = "parallel";
pub const MODEL_AVAILABLE_CAPACITY: &str = "Eligible capacity now";
pub const MODEL_COOLING_CAPACITY: &str = "Capacity cooling down";
pub const MODEL_TERMINAL_COMMAND: &str = "Copy and run this command in a terminal";
pub const MODEL_LANE_SUBSCRIPTION: &str = "Subscription";
pub const MODEL_LANE_API_KEY: &str = "API key";
pub const MODEL_LANE_LOCAL: &str = "Local";
pub const MODEL_LOGIN_EMAIL_UNREADABLE: &str = "The signed-in account email could not be read";
pub const MODEL_COOLING_INVALID: &str = "The cooling time is out of range";
pub const JOB_MODEL_SIGNING_IN: &str = "Signing in to a model provider";
pub const JOB_CANCELLING_MODEL_SIGN_IN: &str = "Cancelling model provider sign-in";
pub const JOB_ADDING_MODEL: &str = "Adding model connection";
pub const MODEL_LOGIN_GROUP: &str = "settings-model-login";
pub const MODEL_LOGIN_FAILED: &str = "Could not sign in. Try again or sign in from a terminal.";
pub const MODEL_LOGIN_POLL_FAILED: &str = "Could not read the sign-in status";
pub const MODEL_LOGIN_CANCEL_FAILED: &str = "Could not cancel the sign-in";
pub const MODEL_LOGIN_UNAVAILABLE: &str = "The CLI for this provider is not installed";
pub const MODEL_FORM_GROUP: &str = "settings-model-form";
pub const MODEL_FORM_INCOMPLETE: &str = "The connection is incomplete";
pub const MODEL_FORM_ENDPOINT_INVALID: &str = "Enter an HTTPS endpoint URL";
pub const MODEL_ADD_OPEN: &str = "Add API key or local endpoint";
pub const MODEL_ADD_CLOSE: &str = "Close";
pub const MODEL_ADD_TITLE: &str = "Other connection types";
pub const MODEL_ADD_SUBMIT: &str = "Add connection";
pub const MODEL_RENAME_SUBMIT: &str = "Save label";
pub const MODEL_RENAME_CANCEL: &str = "Cancel";
pub const MODEL_REMOVE_TITLE: &str = "Remove this connection?";
pub const MODEL_REMOVE_WARNING: &str = "Removing this account deletes its pool registration. Vendor credentials and profile files remain, except an Antigravity sign-in, which is deleted.";
pub const MODEL_REMOVE_CONFIRM: &str = "Confirm removal";
pub const MODEL_FIELD_LABEL: &str = "Account label";
pub const MODEL_FIELD_LABEL_PLACEHOLDER: &str = "Label";
pub const MODEL_FIELD_KEYCHAIN: &str = "Keychain handle";
pub const MODEL_FIELD_KEYCHAIN_PLACEHOLDER: &str = "keychain:account-name";
pub const MODEL_FIELD_ENDPOINT: &str = "Local endpoint URL";
pub const MODEL_FIELD_ENDPOINT_PLACEHOLDER: &str = "https://localhost:11434";
pub const MODEL_FIELD_LANE: &str = "Connection type";
pub const MODEL_FIELD_TOOL: &str = "Tool";
pub const MODEL_FIELD_CONCURRENCY: &str = "Max parallel runs";
pub const MODEL_KEYCHAIN_HELP: &str =
    "Use a keychain reference such as keychain:account-name. No API key is entered here.";
pub const MODEL_ENDPOINT_HELP: &str =
    "Enter the HTTPS endpoint exposed by your local inference service.";

pub fn tool_name(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => MODEL_CLAUDE_NAME,
        AccountToolKind::Codex => MODEL_CODEX_NAME,
        AccountToolKind::Antigravity => MODEL_ANTIGRAVITY_NAME,
    }
}

pub fn model_cooling(time: &str, estimated: bool) -> String {
    if estimated {
        format!("{MODEL_COOLING} {time} ({MODEL_COOLING_ESTIMATED})")
    } else {
        format!("{MODEL_COOLING} {time}")
    }
}

pub fn model_count(count: usize, noun: &str) -> String {
    format!("{count} {noun}")
}
