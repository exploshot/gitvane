use crate::model::ManagedPage;

pub const MANAGED_SECTION: &str = "Managed";
pub const MANAGED_EMPTY: &str = "Nothing is configured here yet.";
pub const MANAGED_FAILED: &str = "Could not be loaded. Select the page again to retry.";
pub const MANAGED_LOADING: &str = "Loading";
pub const MANAGED_LOAD_FAILED: &str = "The managed settings could not be loaded";
pub const MANAGED_MUTATION_FAILED: &str = "The managed setting could not be changed";
pub const MANAGED_LOAD_GROUP: &str = "settings-managed-load";
pub const MANAGED_MUTATION_GROUP: &str = "settings-managed-mutation";
pub const JOB_LOADING_MANAGED: &str = "Loading managed settings";
pub const JOB_CHANGING_MANAGED: &str = "Saving managed setting";
pub const ACTION_DISCONNECT: &str = "Disconnect";
pub const ACTION_ENABLE: &str = "Enable";
pub const ACTION_DISABLE: &str = "Disable";
pub const ACTION_REMOVE: &str = "Remove";
pub const ACTION_ACTIVATE: &str = "Activate";
pub const ACTION_SIGN_COMMITS: &str = "Sign commits";
pub const ACTION_STOP_SIGNING_COMMITS: &str = "Stop signing commits";
pub const ACTION_SIGN_TAGS: &str = "Sign tags";
pub const ACTION_STOP_SIGNING_TAGS: &str = "Stop signing tags";
pub const ACTION_FORMAT_PREFIX: &str = "Use";
pub const SIGNING_FORMAT_TITLE: &str = "Signature format";
pub const SIGNING_KEY_TITLE: &str = "Signing key";
pub const SIGNING_COMMITS_TITLE: &str = "Commit signing";
pub const SIGNING_TAGS_TITLE: &str = "Tag signing";
pub const SIGNING_GPG_PROGRAM_TITLE: &str = "GPG program";
pub const SIGNING_SSH_PROGRAM_TITLE: &str = "SSH signing program";
pub const MODEL_READY: &str = "ready";
pub const MODEL_SIGNED_IN: &str = "signed in";
pub const MODEL_SIGNED_OUT: &str = "signed out";
pub const MODEL_UNREACHABLE: &str = "unreachable";
pub const MODEL_UNAVAILABLE: &str = "unavailable";
pub const VALUE_ON: &str = "On";
pub const VALUE_OFF: &str = "Off";
pub const VALUE_UNSET: &str = "Not set";
pub const LAYER_ACTIVE: &str = "active";
pub const LAYER_INACTIVE: &str = "inactive";
pub const LAYER_CORRUPT: &str = "corrupt";
pub const LAYER_INCOMPATIBLE: &str = "incompatible";
pub const ABOUT_VERSION: &str = "Version";
pub const ABOUT_DATA_DIRECTORY: &str = "Data directory";
pub const ABOUT_SETTINGS_FILE: &str = "Settings file";
pub const ABOUT_SCHEMA: &str = "Store schema";
pub const TOKEN_PERSONAL: &str = "personal access token";
pub const TOKEN_OAUTH: &str = "OAuth";
pub const UNAVAILABLE_ACCOUNT: &str = "unavailable";

pub fn page_label(page: ManagedPage) -> &'static str {
    match page {
        ManagedPage::GitAccounts => "Git host accounts",
        ManagedPage::ModelProviders => "Model providers",
        ManagedPage::CommitSigning => "Commit signing",
        ManagedPage::UserLayers => "Guest layers",
        ManagedPage::About => "About and storage",
    }
}
pub const MANAGED_TASK_FAILED: &str = "Managed settings task failed";
