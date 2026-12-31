use crate::element_ids;
use gpui::{Context, Div};

use super::reload_state::RunsJob;
use super::{AgentSetupSettingsRequested, AgentsView};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{AgentSetupAction, AgentWindow, AgentsMode, Begin, SetupKey};
use crate::organisms::agent_setup_guide;
use crate::views::bind;
use crate::views::open_external;

impl AgentsView {
    pub fn open_setup(&mut self, cx: &mut Context<Self>) {
        self.runs.mode = AgentsMode::Runs;
        self.runs.open_window(AgentWindow::Setup);
        self.load_setup(cx);
        self.sync_environment(cx);
        self.load_worktrees(Some(copy::JOB_LOADING_AGENT_WORKTREES.as_str()), cx);
        cx.notify();
    }

    pub fn refresh_setup(&mut self, cx: &mut Context<Self>) {
        self.load_setup(cx);
        cx.notify();
    }

    pub(super) fn repository_choice_changed(&mut self, cx: &mut Context<Self>) {
        self.setup.gaps.reset();
        self.refresh_setup(cx);
    }

    pub(super) fn sync_setup(&mut self, cx: &mut Context<Self>) {
        if self.setup.needs_check() {
            self.load_setup(cx);
        }
    }

    fn setup_key(&self) -> SetupKey {
        (self.repository.clone(), self.runs.repository_choice())
    }

    fn load_setup(&mut self, cx: &mut Context<Self>) {
        if !self.runs.repository_choice_loaded() {
            return;
        }
        let key = self.setup_key();
        if self.setup.gaps.begin(key.clone()) == Begin::Deferred {
            return;
        }
        let work = self.runs_backend.setup_gaps(key.1);
        let job = RunsJob::new(
            Some(copy::JOB_CHECKING_AGENT_SETUP.as_str()),
            copy::AGENT_SETUP_LOAD_FAILED.as_str(),
            element_ids::AGENT_SETUP_LOAD_GROUP,
        )
        .failing(|view| view.setup.gaps.fail(Some(view.setup_key())));
        self.runs_job(
            job,
            work,
            move |view, gaps, cx| {
                if view.setup.gaps.apply(Some(view.setup_key()), key, gaps) {
                    view.load_setup(cx);
                }
            },
            cx,
        );
    }

    fn setup_action(&mut self, action: AgentSetupAction, cx: &mut Context<Self>) {
        match action {
            AgentSetupAction::Recheck if self.runs.repository_choice_loaded() => {
                self.load_setup(cx);
            }
            AgentSetupAction::Recheck => self.reload_repository_choice(cx),
            AgentSetupAction::OpenSettings(page) => cx.emit(AgentSetupSettingsRequested(page)),
            AgentSetupAction::OpenInstallPage(url) => open_external(
                Ok(Some(url.to_owned())),
                copy::AGENT_SETUP_INSTALL_PAGE_FAILED.as_str(),
                &self.messages,
                None,
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn setup_guide(&self, cx: &mut Context<Self>) -> Div {
        let on_action: ActionHandler<AgentSetupAction> = bind(&cx.entity(), Self::setup_action);
        agent_setup_guide(
            &self.setup,
            self.runs.repository_choice_load(),
            self.runs.repository_choice(),
            &on_action,
        )
    }
}
