use std::path::PathBuf;

use gitvane_core::model_providers::AgentSetupGap;
use shared_types::RepositoryAgentChoice;

use super::load_gate::PanelGate;
use super::managed::ManagedPage;
use crate::copy;

pub type SetupKey = (Option<PathBuf>, Option<RepositoryAgentChoice>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSetupAction {
    Close,
    Recheck,
    OpenSettings(ManagedPage),
    OpenInstallPage(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStepState {
    Checking,
    Unknown,
    Done,
    Missing,
}

pub struct SetupStep {
    pub title: &'static str,
    pub detail: &'static str,
    pub state: SetupStepState,
    pub actions: &'static [(AgentSetupAction, &'static str, &'static str)],
}

const PROVIDER_PAGES: &[(AgentSetupAction, &str, &str)] = &[(
    AgentSetupAction::OpenSettings(ManagedPage::ModelProviders),
    copy::AGENT_SETUP_OPEN_PROVIDERS,
    crate::element_ids::AGENT_SETUP_PROVIDERS_ID,
)];

const IMAGE_PAGES: &[(AgentSetupAction, &str, &str)] = &[
    (
        AgentSetupAction::OpenSettings(ManagedPage::GuestImage),
        copy::AGENT_SETUP_OPEN_IMAGE,
        crate::element_ids::AGENT_SETUP_IMAGE_ID,
    ),
    (
        AgentSetupAction::OpenSettings(ManagedPage::UserLayers),
        copy::AGENT_SETUP_OPEN_LAYERS,
        crate::element_ids::AGENT_SETUP_LAYERS_ID,
    ),
];

const CODEX_INSTALL_URL: &str = "https://developers.openai.com/codex/cli";
const CLAUDE_INSTALL_URL: &str = "https://code.claude.com/docs/en/setup";

const INSTALL_PAGES: &[(AgentSetupAction, &str, &str)] = &[
    (
        AgentSetupAction::OpenInstallPage(CODEX_INSTALL_URL),
        copy::AGENT_SETUP_INSTALL_CODEX,
        crate::element_ids::AGENT_SETUP_CODEX_ID,
    ),
    (
        AgentSetupAction::OpenInstallPage(CLAUDE_INSTALL_URL),
        copy::AGENT_SETUP_INSTALL_CLAUDE,
        crate::element_ids::AGENT_SETUP_CLAUDE_ID,
    ),
];

#[derive(Debug, Default)]
pub struct AgentSetupModel {
    pub gaps: PanelGate<Vec<AgentSetupGap>, SetupKey>,
    requested: bool,
    dismissed: bool,
}

impl AgentSetupModel {
    pub fn request(&mut self) {
        self.requested = true;
        self.dismissed = false;
    }

    pub fn dismiss(&mut self) {
        self.requested = false;
        self.dismissed = true;
    }

    pub fn needs_check(&self) -> bool {
        !self.gaps.ready().is_some_and(Vec::is_empty)
    }

    pub fn incomplete(&self) -> bool {
        self.gaps.ready().is_some_and(|gaps| !gaps.is_empty())
    }

    pub fn visible(&self, no_runs: bool) -> bool {
        self.requested || (no_runs && !self.dismissed && self.incomplete())
    }

    fn step_state(&self, needed: &[AgentSetupGap]) -> SetupStepState {
        match self.gaps.ready() {
            Some(gaps) if gaps.iter().any(|gap| needed.contains(gap)) => SetupStepState::Missing,
            Some(_) => SetupStepState::Done,
            None if !self.gaps.loading() => SetupStepState::Unknown,
            None => SetupStepState::Checking,
        }
    }

    pub fn steps(&self, repository_choice: Option<RepositoryAgentChoice>) -> Vec<SetupStep> {
        let provider = SetupStep {
            title: copy::AGENT_SETUP_STEP_PROVIDER,
            detail: copy::AGENT_SETUP_STEP_PROVIDER_DETAIL,
            state: self.step_state(&[AgentSetupGap::ModelProvider]),
            actions: PROVIDER_PAGES,
        };
        match repository_choice {
            Some(RepositoryAgentChoice::InMicroVm) => vec![
                provider,
                SetupStep {
                    title: copy::AGENT_SETUP_STEP_IMAGE,
                    detail: copy::AGENT_SETUP_IMAGE_DETAIL,
                    state: self.step_state(&[AgentSetupGap::GuestImage, AgentSetupGap::AgentLayer]),
                    actions: IMAGE_PAGES,
                },
            ],
            Some(RepositoryAgentChoice::OnThisComputer) => vec![
                provider,
                SetupStep {
                    title: copy::AGENT_SETUP_STEP_HOST_CLI,
                    detail: copy::AGENT_SETUP_HOST_CLI_DETAIL,
                    state: self.step_state(&[AgentSetupGap::HostCli]),
                    actions: INSTALL_PAGES,
                },
            ],
            Some(RepositoryAgentChoice::NotAllowed) => Vec::new(),
            None => vec![provider],
        }
    }

    pub fn missing_lines(&self) -> Vec<&'static str> {
        self.gaps
            .ready()
            .into_iter()
            .flatten()
            .map(|gap| match gap {
                AgentSetupGap::ModelProvider => copy::AGENT_SETUP_GAP_PROVIDER,
                AgentSetupGap::GuestImage => copy::AGENT_SETUP_GAP_IMAGE,
                AgentSetupGap::AgentLayer => copy::AGENT_SETUP_GAP_LAYER,
                AgentSetupGap::HostCli => copy::AGENT_SETUP_GAP_HOST_CLI,
            })
            .collect()
    }
}

pub fn agent_setup_intro(repository_choice: Option<RepositoryAgentChoice>) -> &'static str {
    match repository_choice {
        Some(RepositoryAgentChoice::InMicroVm) => copy::AGENT_SETUP_INTRO_MICROVM,
        Some(RepositoryAgentChoice::OnThisComputer) => copy::AGENT_SETUP_INTRO_HOST,
        Some(RepositoryAgentChoice::NotAllowed) => copy::AGENT_SETUP_NOT_ALLOWED_LINE,
        None => copy::AGENT_SETUP_INTRO_UNSET,
    }
}
