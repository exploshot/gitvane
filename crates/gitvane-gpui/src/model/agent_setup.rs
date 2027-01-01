use std::path::PathBuf;

use gitvane_core::model_providers::AgentSetupGap;
use shared_types::RepositoryAgentChoice;

use super::load_gate::PanelGate;
use super::managed::ManagedPage;
use crate::copy::{self, About};

pub type SetupKey = (Option<PathBuf>, Option<RepositoryAgentChoice>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSetupAction {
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
    pub title: ::texts::Text,
    pub about: &'static About,
    pub state: SetupStepState,
    pub actions: &'static [(AgentSetupAction, ::texts::Text, &'static str)],
}

const PROVIDER_PAGES: &[(AgentSetupAction, ::texts::Text, &str)] = &[(
    AgentSetupAction::OpenSettings(ManagedPage::ModelProviders),
    copy::COMMON_OPEN_MODEL_PROVIDERS,
    crate::element_ids::AGENT_SETUP_PROVIDERS_ID,
)];

const IMAGE_PAGES: &[(AgentSetupAction, ::texts::Text, &str)] = &[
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

const INSTALL_PAGES: &[(AgentSetupAction, ::texts::Text, &str)] = &[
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
}

impl AgentSetupModel {
    pub fn needs_check(&self) -> bool {
        !self.gaps.ready().is_some_and(Vec::is_empty)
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
            about: &copy::ABOUT_ROW_AGENT_PROVIDER,
            state: self.step_state(&[AgentSetupGap::ModelProvider]),
            actions: PROVIDER_PAGES,
        };
        match repository_choice {
            Some(RepositoryAgentChoice::InMicroVm) => vec![
                provider,
                SetupStep {
                    title: copy::AGENT_SETUP_STEP_IMAGE,
                    about: &copy::ABOUT_ROW_AGENT_IMAGE,
                    state: self.step_state(&[AgentSetupGap::GuestImage, AgentSetupGap::AgentLayer]),
                    actions: IMAGE_PAGES,
                },
            ],
            Some(RepositoryAgentChoice::OnThisComputer) => vec![
                provider,
                SetupStep {
                    title: copy::AGENT_SETUP_STEP_HOST_CLI,
                    about: &copy::ABOUT_ROW_AGENT_PROGRAM,
                    state: self.step_state(&[AgentSetupGap::HostCli]),
                    actions: INSTALL_PAGES,
                },
            ],
            Some(RepositoryAgentChoice::NotAllowed) => Vec::new(),
            None => vec![provider],
        }
    }
}
