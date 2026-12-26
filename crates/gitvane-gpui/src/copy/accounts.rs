use shared_errors::CredentialStoreUnavailableReason;
use shared_types::gitvane_account::GitVaneConnectionState;
use shared_types::provider::{ProviderCompatibilityVerdict, ProviderSignInState};

pub const ACCOUNT_DETAIL_SEPARATOR: &str = " - ";
pub const ACCOUNTS_EMPTY: &str =
    "Connect a GitHub, GitLab or Forgejo account to load repository issues and pull requests.";
pub const ACCOUNT_MENU: &str = "Account menu";
pub const ACCOUNT_MANAGE: &str = "Manage accounts";
pub const ACCOUNT_CARD_DESCRIPTION: &str = "Git hosts you are signed in to. \
    Sign in or connect a token to browse repositories and pull requests.";
pub const ACCOUNT_TRACKERS_DESCRIPTION: &str =
    "Issue trackers such as YouTrack and Jira used to link issues to commits and branches.";
pub const ACCOUNT_SIGN_IN_HELP: &str = "GitVane opens your browser to authorise this device. \
    Tokens are saved in the OS keychain.";
pub const ACCOUNT_TAB_TOKEN: &str = "Access token";
pub const ACCOUNT_SIGN_IN_GITHUB: &str = "Sign in with GitHub";
pub const ACCOUNT_SIGN_IN_GITLAB: &str = "Sign in with GitLab";
pub const ACCOUNT_SIGN_IN_OPENING: &str = "Opening your browser…";
pub const ACCOUNT_SIGN_IN_WAITING: &str = "Waiting for your approval…";
pub const ACCOUNT_SIGN_IN_EXCHANGING: &str = "Finishing sign-in…";
pub const ACCOUNT_SIGN_IN_CODE: &str = "Enter this code in your browser";
pub const ACCOUNT_SIGN_IN_COPY_CODE: &str = "Copy code";
pub const ACCOUNT_SIGN_IN_CODE_HELP: &str =
    "Your provider asks for this one-time code. GitVane never shows your access token.";
pub const ACCOUNT_SIGN_IN_OPEN_VERIFICATION: &str = "Open verification page";
pub const ACCOUNT_SIGN_IN_EXPIRES: &str = "Expires in";
pub const ACCOUNT_SIGN_IN_POLL_FAILED: &str = "Sign-in status could not be read";
pub const ACCOUNT_SIGN_IN_CANCEL_FAILED: &str = "Sign-in could not be cancelled";
pub const ACCOUNT_SIGN_IN_OPEN_FAILED: &str = "The verification page could not be opened";
pub const ACCOUNT_SIGN_IN_EXPIRED: &str = "The sign-in code expired";
pub const ACCOUNT_SIGN_IN_DENIED: &str = "Sign-in was denied";
pub const ACCOUNT_SIGN_IN_FAILED: &str = "Sign-in did not complete";
pub const ACCOUNT_CONNECT_FAILED: &str = "The account could not be connected";
pub const ACCOUNT_SIGN_IN_UNAVAILABLE: &str = "Sign-in is not available in this session";
pub const ACCOUNT_SIGN_IN_NOT_CONFIGURED: &str =
    "Sign-in is not configured for this build. Connect with a token instead.";
pub const ACCOUNT_SCOPE: &str = "Access";
pub const ACCOUNT_SCOPE_FULL: &str = "Full access";
pub const ACCOUNT_SCOPE_READ_ONLY: &str = "Read only";
pub const ACCOUNT_API_ORIGIN_PLACEHOLDER: &str = "https://api.example.com";
pub const ACCOUNT_WEB_ORIGIN_PLACEHOLDER: &str = "https://example.com";
pub const ACCOUNT_TOKEN_PLACEHOLDER: &str = "Paste your access token";
pub const ACCOUNT_KEEP_STORED_PLACEHOLDER: &str = "Leave empty to keep the stored value";
pub const ACCOUNT_PROXY_PLACEHOLDER: &str = "Optional proxy URL";
pub const ACCOUNT_TRUSTED_ROOT_PLACEHOLDER: &str = "Optional PEM certificate";
pub const ACCOUNT_SIGN_IN_GROUP: &str = "settings-account-sign-in";
pub const ACCOUNT_CONNECT_GROUP: &str = "settings-account-connect";
pub const JOB_SIGNING_IN: &str = "Signing in to a Git host";
pub const JOB_CONNECTING_ACCOUNT: &str = "Connecting Git host account";
pub const JOB_CANCELLING_SIGN_IN: &str = "Cancelling sign-in";
pub const ACCOUNT_CONNECTED_TITLE: &str = "Connected accounts";
pub const ACCOUNT_PROVIDER: &str = "Provider";
pub const ACCOUNT_GITHUB: &str = "GitHub";
pub const ACCOUNT_GITLAB: &str = "GitLab";
pub const ACCOUNT_FORGEJO: &str = "Forgejo";
pub const ACCOUNT_YOUTRACK: &str = "YouTrack";
pub const ACCOUNT_JIRA: &str = "Jira Cloud";
pub const ACCOUNT_BASE_URL: &str = "Site URL";
pub const ACCOUNT_BASE_URL_PLACEHOLDER: &str = "https://tracker.example.com";
pub const ACCOUNT_EMAIL: &str = "Account email";
pub const ACCOUNT_EMAIL_PLACEHOLDER: &str = "you@example.com";
pub const ACCOUNT_HOSTING: &str = "Hosting";
pub const ACCOUNT_CLOUD: &str = "Cloud";
pub const ACCOUNT_SELF_HOSTED: &str = "Self-hosted";
pub const ACCOUNT_API_ORIGIN: &str = "API URL";
pub const ACCOUNT_WEB_ORIGIN: &str = "Web URL";
pub const ACCOUNT_TOKEN: &str = "API token";
pub const ACCOUNT_TOKEN_KIND: &str = "Token type";
pub const ACCOUNT_TOKEN_HELP: &str = "Use a token with repository read access and permission \
    to submit reviews. Tokens are saved in the OS keychain.";
pub const ACCOUNT_FORGEJO_TOKEN_HELP: &str = "Use an access token with the scopes read:user, \
    write:repository and write:issue. The API URL is the web URL followed by /api/v1. \
    Tokens are saved in the OS keychain.";
pub const ACCOUNT_TRACKER_TOKEN_HELP: &str = "Tokens are saved in the OS keychain.";
pub const ACCOUNT_TRACKERS_TITLE: &str = "Issue trackers";
pub const ACCOUNT_CONNECT_TRACKER: &str = "Connect issue tracker";
pub const ACCOUNT_TRACKERS_EMPTY: &str = "No issue trackers connected";
pub const ACCOUNT_SOURCE: &str = "Source";
pub const ACCOUNT_PROXY: &str = "Proxy URL";
pub const ACCOUNT_TRUSTED_ROOT: &str = "Trusted CA certificate (PEM)";
pub const ACCOUNT_CONNECT: &str = "Connect account";
pub const ACCOUNT_CONNECT_SUBMIT: &str = "Connect";
pub const ACCOUNT_SAVE_EDIT: &str = "Save";
pub const ACCOUNT_REPLACE_TOKEN_ACTION: &str = "Replace token";
pub const ACCOUNT_REPLACE_TOKEN: &str = "Replace token and save";
pub const ACCOUNT_REMOVE_REMAINING: &str = "Remove remaining credentials";
pub const ACCOUNT_EDIT_TRACKER: &str = "Edit issue tracker";
pub const ACCOUNT_LABEL: &str = "Connection name";
pub const ACCOUNT_LABEL_PLACEHOLDER: &str = "Defaults to the site address";
pub const ACCOUNT_PREFIXES: &str = "Project key override";
pub const ACCOUNT_PREFIXES_PLACEHOLDER: &str = "ABC, DEF";
pub const ACCOUNT_PREFIXES_HINT: &str = "Keys are detected from branch names and commit \
    subjects. Enter uppercase keys separated by commas to override detection.";
pub const ACCOUNT_BIND_PREFIXES: &str = "Save override";
pub const ACCOUNT_CLEAR_PREFIXES: &str = "Clear override";
pub const ACCOUNT_FORM_INCOMPLETE: &str = "The connection form is incomplete";
pub const ACCOUNT_FORM_GROUP: &str = "settings-account-form";
#[cfg(target_os = "macos")]
pub const ACCOUNT_CREDENTIAL_WAITING: &str = "macOS is asking whether GitVane may read your saved \
    sign-in. Choose Always Allow. This comes once after each update.";
#[cfg(not(target_os = "macos"))]
pub const ACCOUNT_CREDENTIAL_WAITING: &str = "Your keyring is asking before GitVane may read your \
    saved sign-in. Answer it, for example with your keyring password.";
pub const ACCOUNT_CREDENTIAL_PROMPT_CLOSED: &str = "The system keychain needs your permission \
    before GitVane may read your saved sign-in. Ask again to allow it.";
pub const ACCOUNT_CREDENTIAL_UNFINISHED: &str = "The system keychain did not answer in time, \
    so this was not finished. Answer its question, then do it again.";
pub const KEYCHAIN_SUMMARY: &str = "Saved sign-in not read yet";
pub const KEYCHAIN_ASK_AGAIN: &str = "Ask again";
pub const KEYCHAIN_SET_ASIDE: &str = "Set old file aside";
pub const ACCOUNT_CREDENTIAL_UNOPENABLE: &str = "The saved sign-ins cannot be opened. \
    Set the old file aside, then sign in again. The old file is kept.";
pub const ACCOUNT_CREDENTIAL_LOCKED: &str =
    "Keychain access is locked. Unlock the keychain and retry.";
pub const ACCOUNT_CREDENTIAL_DENIED: &str = "Keychain access was denied. Ask again to allow it.";
pub const ACCOUNT_CREDENTIAL_SERVICE_MISSING: &str = "No credential service is running. \
    Start a Secret Service provider such as GNOME Keyring or KWallet, then try again.";
pub const ACCOUNT_CREDENTIAL_UNRECOGNISED: &str =
    "The credential service failed for an unrecognised reason. Retry saved accounts.";

pub fn account_field_required(label: &str) -> String {
    format!("{label} is required")
}

pub fn sign_in_failure(state: ProviderSignInState) -> &'static str {
    match state {
        ProviderSignInState::Expired => ACCOUNT_SIGN_IN_EXPIRED,
        ProviderSignInState::Denied => ACCOUNT_SIGN_IN_DENIED,
        _ => ACCOUNT_SIGN_IN_FAILED,
    }
}

pub const ACCOUNT_GITVANE_GROUP: &str = "settings-account-gitvane";
pub const ACCOUNT_GITVANE_TITLE: &str = "GitVane account";
pub const ACCOUNT_GITVANE_CONNECT: &str = "Connect GitVane account";
pub const ACCOUNT_GITVANE_DISCONNECT: &str = "Disconnect";
pub const ACCOUNT_GITVANE_DISCONNECTED: &str = "Not connected";
pub const ACCOUNT_GITVANE_UNCONFIGURED: &str = "This build has no GitVane server";
pub const ACCOUNT_GITVANE_PENDING: &str = "Waiting for your approval in the browser";
pub const ACCOUNT_GITVANE_CONNECTED: &str = "Connected";
pub const ACCOUNT_GITVANE_ENDPOINT_PENDING: &str =
    "Endpoint registration pending. Check account status to retry.";
pub const ACCOUNT_GITVANE_REVOKED: &str = "This device was revoked. Disconnect to clear it.";
pub const ACCOUNT_GITVANE_FAILED: &str = "The GitVane account did not connect";
pub const ACCOUNT_GITVANE_STATUS_FAILED: &str = "The GitVane account status could not be read";
pub const ACCOUNT_GITVANE_DISCONNECT_FAILED: &str = "The GitVane account could not be disconnected";
pub const ACCOUNT_GITVANE_UNAVAILABLE: &str = "GitVane account is not available in this session";
pub const JOB_CONNECTING_GITVANE: &str = "Connecting GitVane account";
pub const JOB_DISCONNECTING_GITVANE: &str = "Disconnecting GitVane account";
pub const JOB_LOADING_GITVANE: &str = "Checking GitVane account";

pub fn gitvane_state_line(state: GitVaneConnectionState) -> &'static str {
    match state {
        GitVaneConnectionState::Pending => ACCOUNT_GITVANE_PENDING,
        GitVaneConnectionState::Connected => ACCOUNT_GITVANE_CONNECTED,
        GitVaneConnectionState::Revoked => ACCOUNT_GITVANE_REVOKED,
        GitVaneConnectionState::Unconfigured => ACCOUNT_GITVANE_UNCONFIGURED,
        GitVaneConnectionState::Disconnected
        | GitVaneConnectionState::Denied
        | GitVaneConnectionState::Expired
        | GitVaneConnectionState::Cancelled => ACCOUNT_GITVANE_DISCONNECTED,
    }
}

pub fn gitvane_failure(state: GitVaneConnectionState) -> &'static str {
    match state {
        GitVaneConnectionState::Denied => ACCOUNT_SIGN_IN_DENIED,
        GitVaneConnectionState::Expired => ACCOUNT_SIGN_IN_EXPIRED,
        _ => ACCOUNT_GITVANE_FAILED,
    }
}

pub fn account_expires(seconds: u32) -> String {
    format!("{ACCOUNT_SIGN_IN_EXPIRES} {seconds}s")
}

const ORIGIN_SCHEME: &str = "https://";
const ORIGIN_DEFAULT_PORT: &str = ":443";

fn origin_host(origin: &str) -> &str {
    origin.trim_start_matches(ORIGIN_SCHEME).trim_end_matches(ORIGIN_DEFAULT_PORT)
}

pub fn account_detail(origin: &str, token: &str, verdict: Option<String>) -> String {
    std::iter::once(origin_host(origin).to_owned())
        .chain(std::iter::once(token.to_owned()))
        .chain(verdict)
        .collect::<Vec<_>>()
        .join(ACCOUNT_DETAIL_SEPARATOR)
}

pub fn compatibility_verdict(verdict: ProviderCompatibilityVerdict, minimum: &str) -> String {
    match verdict {
        ProviderCompatibilityVerdict::Compatible => format!("Supported (minimum {minimum})"),
        ProviderCompatibilityVerdict::BelowMinimum => {
            format!("Below the supported minimum {minimum}")
        }
        ProviderCompatibilityVerdict::Unverified => {
            format!("Version not disclosed; minimum {minimum} not verified")
        }
    }
}

pub fn credential_note(reason: CredentialStoreUnavailableReason) -> &'static str {
    match reason {
        CredentialStoreUnavailableReason::Slow => ACCOUNT_CREDENTIAL_WAITING,
        CredentialStoreUnavailableReason::PromptPending => ACCOUNT_CREDENTIAL_PROMPT_CLOSED,
        CredentialStoreUnavailableReason::Locked => ACCOUNT_CREDENTIAL_LOCKED,
        CredentialStoreUnavailableReason::Denied => ACCOUNT_CREDENTIAL_DENIED,
        CredentialStoreUnavailableReason::ServiceMissing => ACCOUNT_CREDENTIAL_SERVICE_MISSING,
        CredentialStoreUnavailableReason::Unopenable => ACCOUNT_CREDENTIAL_UNOPENABLE,
        CredentialStoreUnavailableReason::Unrecognised => ACCOUNT_CREDENTIAL_UNRECOGNISED,
        CredentialStoreUnavailableReason::Unfinished => ACCOUNT_CREDENTIAL_UNFINISHED,
    }
}

pub const ACCOUNT_GITVANE_WATCH_FAILED: &str = "GitVane account updates stopped";

pub const TOKEN_EXPIRED: &str = "Token expired";
pub const TOKEN_EXPIRES_SOON: &str = "Token expires soon";
pub const TOKEN_EXPIRY_UNREAD: &str = "Token expiry not read";
pub const TOKEN_EXPIRY_INVALID: &str = "The token expiry date is not a date";

pub fn token_expiry_step(day: &str) -> String {
    format!("Token expires {day}. Create a new token and sign in again.")
}

pub fn token_expires(day: &str) -> String {
    format!("Token expires {day}")
}
