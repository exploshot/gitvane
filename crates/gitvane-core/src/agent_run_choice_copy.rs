use shared_types::RepositoryAgentChoice;

pub const AGENT_RUN_CHOICE_NOT_ALLOWED_KEY: &str = "not-allowed";
pub const AGENT_RUN_CHOICE_THIS_COMPUTER_KEY: &str = "this-computer";
pub const AGENT_RUN_CHOICE_MICROVM_KEY: &str = "microvm";
pub const AGENT_RUN_CHOICE_NOT_SET_TEXT: &str = "not set";

pub const AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT: &str = "No agent starts in this repository.";
pub const AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT: &str = "The agent runs as you: it can read and change your files, use your keys and your \
     network, and change GitVane's own settings. A separate worktree only avoids mix-ups; \
     it does not protect you. A program it leaves in the background can keep running after \
     Stop.";
pub const AGENT_RUN_CHOICE_MICROVM_TEXT: &str = "The agent runs in a small virtual machine and works on a copy of this repository's \
     files. This needs virtualization on this computer and a download.";
const AGENT_RUN_FORK_CONFIRMATION_PREFIX: &str = "GitVane cannot tell that this code is yours or on your remote. The agent or check runs \
     it as you. Run it for commit ";
const AGENT_RUN_FORK_CONFIRMED_PREFIX: &str = "Agents and checks may now run as you on commit ";

pub fn agent_run_choice_key(choice: RepositoryAgentChoice) -> &'static str {
    match choice {
        RepositoryAgentChoice::NotAllowed => AGENT_RUN_CHOICE_NOT_ALLOWED_KEY,
        RepositoryAgentChoice::OnThisComputer => AGENT_RUN_CHOICE_THIS_COMPUTER_KEY,
        RepositoryAgentChoice::InMicroVm => AGENT_RUN_CHOICE_MICROVM_KEY,
    }
}

pub fn parse_agent_run_choice(value: &str) -> Option<RepositoryAgentChoice> {
    match value {
        AGENT_RUN_CHOICE_NOT_ALLOWED_KEY => Some(RepositoryAgentChoice::NotAllowed),
        AGENT_RUN_CHOICE_THIS_COMPUTER_KEY => Some(RepositoryAgentChoice::OnThisComputer),
        AGENT_RUN_CHOICE_MICROVM_KEY => Some(RepositoryAgentChoice::InMicroVm),
        _ => None,
    }
}

pub fn agent_run_choice_text(choice: RepositoryAgentChoice) -> &'static str {
    match choice {
        RepositoryAgentChoice::NotAllowed => AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
        RepositoryAgentChoice::OnThisComputer => AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT,
        RepositoryAgentChoice::InMicroVm => AGENT_RUN_CHOICE_MICROVM_TEXT,
    }
}

pub fn agent_run_fork_confirmation_prompt(short_commit: &str) -> String {
    format!("{AGENT_RUN_FORK_CONFIRMATION_PREFIX}{short_commit}?")
}

pub fn agent_run_fork_confirmed_text(short_commit: &str) -> String {
    format!("{AGENT_RUN_FORK_CONFIRMED_PREFIX}{short_commit}.")
}
