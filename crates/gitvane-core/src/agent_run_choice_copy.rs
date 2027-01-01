use shared_types::RepositoryAgentChoice;

pub const AGENTS_DOCS_URL: &str = crate::docs_page!("agents.md");
pub const AGENT_RUN_CHOICE_NOT_ALLOWED_KEY: &str = "not-allowed";
pub const AGENT_RUN_CHOICE_THIS_COMPUTER_KEY: &str = "this-computer";
pub const AGENT_RUN_CHOICE_MICROVM_KEY: &str = "microvm";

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
