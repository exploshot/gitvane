use crate::model::WizardStep;

pub const FORGE_TITLE: &str = "Clone from forge";
pub const FORGE_SEARCH_PLACEHOLDER: &str = "Search repositories";
pub const FORGE_OWNER_ALL: &str = "All owners";
pub const FORGE_NOT_CONNECTED: &str =
    "Connect a GitHub, GitLab or Forgejo account to browse its repositories.";
pub const FORGE_CONNECT: &str = "Connect account";
pub const FORGE_EMPTY: &str = "No repositories found.";
pub const FORGE_NOT_LOADED: &str = "The repositories are not loaded.";
pub const FORGE_LIST_FAILED: &str = "Could not list the repositories.";
pub const FORGE_LOCAL_REPOSITORY_UNAVAILABLE: &str =
    "Could not check a local repository for clones.";
pub const FORGE_LOAD_MORE: &str = "Load more";
pub const FORGE_CLONE: &str = "Clone";
pub const FORGE_CLONED: &str = "Cloned";
pub const FORGE_CLOSE: &str = "Close";
pub const FORGE_BACK: &str = "Back";
pub const FORGE_NEXT: &str = "Next";
pub const FORGE_SKIP: &str = "Skip";
pub const FORGE_FOLDER: &str = "Clone into";
pub const FORGE_CHANGE_FOLDER: &str = "Change";

pub fn forge_clone_target(folder: &str, name: &str) -> String {
    format!("{FORGE_FOLDER} {}", super::home_relative(std::path::Path::new(folder).join(name)))
}

pub const FORGE_BROWSE_PROMPT: &str = "Choose clone folder";
pub const FORGE_VISIBILITY_PUBLIC: &str = "Public";
pub const FORGE_VISIBILITY_PRIVATE: &str = "Private";
pub const FORGE_VISIBILITY_INTERNAL: &str = "Internal";
pub const FORGE_RUNTIME_UNAVAILABLE: &str = "The repository runtime is not ready.";
pub const FORGE_CLONE_INVALID: &str = "Could not prepare the clone.";
pub const JOB_LISTING_FORGE: &str = "Listing forge repositories";
pub const WIZARD_WELCOME_TITLE: &str = "Welcome to GitVane";
pub const WELCOME_CONNECT_TITLE: &str = "Connect an account";
pub const WELCOME_CONNECT_LINE: &str = "Pull requests and private repositories.";
pub const WELCOME_CLONE_TITLE: &str = "Clone a repository";
pub const WELCOME_CLONE_LINE: &str = "From an account or by address.";
pub const WELCOME_OPEN_TITLE: &str = "Open a folder";
pub const WELCOME_OPEN_LINE: &str = "A repository already on this computer.";
pub const WELCOME_OPEN: &str = "Open";
pub const WIZARD_CHOOSE_TITLE: &str = "Choose repositories";
pub const WIZARD_DESTINATION_TITLE: &str = "Choose a destination";
pub const WIZARD_REOPEN: &str = "Set up repositories";
pub const WIZARD_NOTHING_SELECTED: &str = "Choose at least one repository first.";

pub fn wizard_title(step: WizardStep) -> &'static str {
    match step {
        WizardStep::Welcome => WIZARD_WELCOME_TITLE,
        WizardStep::Choose => WIZARD_CHOOSE_TITLE,
        WizardStep::Destination => WIZARD_DESTINATION_TITLE,
    }
}

pub fn wizard_clone_selected(count: usize) -> String {
    format!("Clone {count} selected")
}

pub fn forge_stars(stars: u64) -> String {
    format!("★ {stars}")
}

pub fn forge_account_label(kind: &str, login: &str) -> String {
    format!("{kind} · {login}")
}
