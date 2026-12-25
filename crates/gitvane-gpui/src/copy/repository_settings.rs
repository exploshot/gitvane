pub const REPO_SETTINGS_TITLE: &str = "Repository settings";
pub const REPO_SETTINGS_CLOSE: &str = "Back to repository";
pub const REPO_SETTINGS_NAV_CAPTION: &str = "This repository";
pub const REPO_SETTINGS_DESCRIPTION_GENERAL: &str =
    "Where this repository lives and how GitVane treats it.";
pub const REPO_SETTINGS_DESCRIPTION_INTEGRATIONS: &str =
    "Issue trackers and provider accounts used by this repository.";
pub const REPO_SETTINGS_DESCRIPTION_RULES: &str =
    "Rules, skills and MCP configuration for this repository.";
pub const REPO_SETTINGS_DESCRIPTION_ACCESS: &str = "Repositories this application may open.";
pub const REPO_SETTINGS_GROUP_OVERVIEW: &str = "Overview";
pub const REPO_SETTINGS_GROUP_REMOTES: &str = "Remotes";
pub const REPO_SETTINGS_GROUP_GRANTS: &str = "Granted repositories";
pub const REPO_SETTINGS_TAB_GENERAL: &str = "General";
pub const REPO_SETTINGS_TAB_INTEGRATIONS: &str = "Integrations";
pub const REPO_SETTINGS_TAB_RULES: &str = "Rules, skills & MCP";
pub const REPO_SETTINGS_TAB_ACCESS: &str = "Repository access";
pub const REPO_SETTINGS_TAB_AGENTS: &str = "Agents";
pub const REPO_SETTINGS_DESCRIPTION_AGENTS: &str =
    "Where agents of this repository may run, and what they may do through GitVane.";
pub const REPO_SETTINGS_GROUP_AGENTS: &str = "Agent runs";
pub const REPO_SETTINGS_PATH: &str = "Repository path";
pub const REPO_SETTINGS_BRANCH: &str = "Current branch";
pub const REPO_SETTINGS_REMOTES: &str = "Remotes";
pub const REPO_SETTINGS_NO_REMOTES: &str = "No remotes configured";
pub const REPO_SETTINGS_REMOTE_SEPARATOR: &str = ", ";
pub const REPO_SETTINGS_STRUCTURAL_MERGE: &str = "Structural merge resolution";
pub const REPO_SETTINGS_ENDPOINT_UNAVAILABLE: &str =
    "Repository settings are not available for a repository opened over a remote endpoint.";
pub const REPO_SETTINGS_GROUP_LFS: &str = "Large files";
pub const REPO_SETTINGS_LFS_ADDRESS: &str = "Confirmed address";
pub const REPO_SETTINGS_LFS_FORGET: &str = "Forget";
pub const JOB_FORGETTING_LFS_ADDRESS: &str = "Forgetting the address for large files";
pub const LFS_ADDRESS_LOAD_FAILED: &str = "Could not load the address for large files";
pub const LFS_ADDRESS_FORGET_FAILED: &str = "Could not forget the address for large files";
pub const REPO_SETTINGS_RULES_UNAVAILABLE: &str = "This view does not yet provide controls to display or edit repository rules, skills and MCP configuration.";
pub const REPO_SETTINGS_PROVIDER_UNKNOWN: &str = "Provider not available";
pub const REPO_SETTINGS_PROVIDER_GITHUB: &str = "GitHub";
pub const REPO_SETTINGS_PROVIDER_GITLAB: &str = "GitLab";
pub const REPO_SETTINGS_PROVIDER_FORGEJO: &str = "Forgejo";
pub const REPO_SETTINGS_NOT_CONNECTED: &str = "Not connected";
pub const REPO_SETTINGS_CONNECTED_AS: &str = "Connected as";
pub const REPO_SETTINGS_LOGIN_SEPARATOR: &str = ", ";
pub const REPO_SETTINGS_GRANTS_EMPTY: &str = "No repositories are authorized";
pub const REPO_SETTINGS_GRANT_GRANTED: &str = "Granted";
pub const REPO_SETTINGS_GRANT_ACTIVE: &str = "Active in this session";
pub const REPO_SETTINGS_GRANT_NEEDS_AUTHORIZATION: &str = "Needs authorization";
pub const REPO_SETTINGS_GRANT_TIMESTAMP_INVALID: &str = "Grant time is out of range";
pub const REPO_SETTINGS_REVOKE_TITLE: &str = "Revoke access to";
pub const REPO_SETTINGS_REVOKE_WARNING: &str =
    "GitVane will no longer be allowed to open this repository until it is authorized again.";
pub const REPO_SETTINGS_REVOKE_OPEN_REPOSITORY: &str =
    "This repository is open and cannot have its own access revoked";
pub const REPO_SETTINGS_REVOKE_STALE: &str = "This repository is no longer in the access list";
pub const JOB_LOADING_SETTINGS: &str = "Loading repository settings";
pub const JOB_LOADING_ACCOUNTS: &str = "Loading provider accounts";
pub const JOB_LOADING_GRANTS: &str = "Loading repository access";
pub const JOB_SAVING_REPOSITORY_SETTING: &str = "Saving repository setting";
pub const REPO_SETTINGS_AUTHORIZE: &str = "Choose folder to authorize";
pub const REPO_SETTINGS_AUTHORIZING: &str = "Choosing folder\u{2026}";
pub const REPO_SETTINGS_ACCESS_DESCRIPTION: &str = "Every repository this application has been granted access to, on disk. Nothing here expires automatically \u{2014} revoke a repository explicitly to take access back.";
pub const REPO_SETTINGS_ACCESS_HELP: &str = "Choose the repository again in the system folder picker to grant access, then return to its saved tab and retry loading it.";
pub const REPO_SETTINGS_AUTHORIZE_PROMPT: &str = "Authorize";
pub const JOB_AUTHORIZING_GRANT: &str = "Authorizing repository access";
pub const GRANT_AUTHORIZE_FAILED: &str = "Could not authorize repository";
pub const JOB_REVOKING_GRANT: &str = "Revoking repository access";
pub const ACCOUNTS_LOAD_FAILED: &str = "Could not load provider accounts";
pub const GRANTS_LOAD_FAILED: &str = "Could not load repository access";
pub const SETTING_SAVE_FAILED: &str = "Could not save the repository setting";
pub const GRANT_REVOKE_FAILED: &str = "Could not revoke repository access";
pub const REPO_SETTINGS_CONNECT: &str = "Connect";
pub const JOB_LOADING_TRACKERS: &str = "Loading issue trackers";
pub const JOB_DISCONNECTING_ACCOUNT: &str = "Disconnecting Git host account";
pub const JOB_REMOVING_TRACKER: &str = "Disconnecting issue tracker";
pub const TRACKER_EMAIL_LOAD_FAILED: &str = "Could not load the stored Jira email";
pub const TRACKERS_LOAD_FAILED: &str = "Could not load issue trackers";
pub const ACCOUNT_DISCONNECT_FAILED: &str = "The account could not be disconnected";
pub const TRACKER_REMOVE_FAILED: &str = "The issue tracker could not be disconnected";
pub const TRACKER_CONNECT_FAILED: &str = "The issue tracker could not be connected";
pub const TRACKER_PARTIAL_METADATA: &str = "Connection setup is incomplete. Credentials may have \
     changed; settings were not saved";
pub const TRACKER_PARTIAL_CLEANUP: &str = "The incomplete connection could not be cleaned up. \
     Remove the remaining credentials";
pub const TRACKER_TOKEN_REQUIRED: &str = "Tracker connections need an access token";
pub const TRACKER_EMAIL_REQUIRED: &str = "Jira Cloud needs an account email";
pub const REPO_SETTINGS_EDIT: &str = "Edit";
pub const REPO_SETTINGS_PREFIXES: &str = "Project keys";
pub const REPO_SETTINGS_PREFIX_SEPARATOR: &str = ", ";
pub const TRACKER_EDIT_FAILED: &str = "The issue tracker could not be edited";
pub const TRACKER_BIND_FAILED: &str = "The project key override could not be saved";
pub const TRACKER_UNBIND_FAILED: &str = "The project key override could not be cleared";
pub const TRACKER_PROJECT_LOOKUP_FAILED: &str = "Issue prefixes could not be verified";
pub const TRACKER_BINDINGS_LOAD_FAILED: &str = "Project key overrides could not be loaded";
pub const JOB_LOADING_TRACKER_BINDINGS: &str = "Loading project key overrides";
pub const JOB_DETECTING_TRACKER_BINDINGS: &str = "Detecting project keys";
pub const JOB_BINDING_TRACKER: &str = "Saving project key override";
pub const JOB_UNBINDING_TRACKER: &str = "Clearing project key override";
pub const REPO_SETTINGS_DISCONNECT_TITLE: &str = "Disconnect this account?";
pub const REPO_SETTINGS_DISCONNECT_WARNING: &str =
    "The account is removed from GitVane for every repository, not only this one.";
pub const REPO_SETTINGS_TARGET_VANISHED: &str = "The item no longer exists; nothing was changed.";
pub const REPO_SETTINGS_CHANGE_FAILED: &str = "The confirmed change could not be applied";
pub const REPO_SETTINGS_REMOVE_TRACKER_TITLE: &str = "Disconnect this issue tracker?";
pub const REPO_SETTINGS_REMOVE_TRACKER_WARNING: &str =
    "The stored credential is deleted and the tracker is removed for every repository.";
pub const REMOTE_NOT_CONNECTED_PREFIX: &str = "No connected account found for remote ";
pub const CONNECT_REMOTE_UNAVAILABLE: &str = "This remote cannot be connected";
pub const INTEGRATIONS_UNAVAILABLE: &str = "Integrations are unavailable in this session";

pub fn remote_not_connected(remote: &str) -> String {
    format!("{REMOTE_NOT_CONNECTED_PREFIX}{remote}")
}

pub fn grants_unreadable(count: usize) -> String {
    format!("Unreadable repository access records: {count}")
}

pub const GRANTS_IDENTITY_CHANGED: &str =
    "These repositories changed identity since they were authorized";
