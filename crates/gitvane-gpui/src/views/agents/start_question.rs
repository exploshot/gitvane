use gpui::{AnyElement, Context};
use shared_types::RepositoryAgentChoice;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::element_ids::{
    AGENT_ACCESS_CHOICE_MODAL_SELECTOR, AGENT_ACCESS_FORK_MODAL_SELECTOR, AGENT_ACCESS_FORK_RUN_ID,
    AGENT_ACCESS_IN_MICRO_VM_ID, AGENT_ACCESS_NOT_ALLOWED_ID, AGENT_ACCESS_ON_THIS_COMPUTER_ID,
};
use crate::model::{AgentRunAction, AgentStartQuestion, PendingAgentStart, short_oid};
use crate::organisms::{AgentAccessModal, AgentAccessOption, agent_access_modal};

const CHOICE_OPTIONS: [AgentAccessOption<AgentRunAction>; 3] = [
    AgentAccessOption {
        id: AGENT_ACCESS_ON_THIS_COMPUTER_ID,
        label: copy::AGENT_ACCESS_ON_THIS_COMPUTER_LABEL,
        detail: copy::AGENT_ACCESS_ON_THIS_COMPUTER_DETAIL,
        action: AgentRunAction::ChooseAgentAccess(RepositoryAgentChoice::OnThisComputer),
    },
    AgentAccessOption {
        id: AGENT_ACCESS_IN_MICRO_VM_ID,
        label: copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
        detail: copy::AGENT_ACCESS_IN_MICRO_VM_DETAIL,
        action: AgentRunAction::ChooseAgentAccess(RepositoryAgentChoice::InMicroVm),
    },
    AgentAccessOption {
        id: AGENT_ACCESS_NOT_ALLOWED_ID,
        label: copy::AGENT_ACCESS_NOT_ALLOWED_LABEL,
        detail: copy::AGENT_ACCESS_NOT_ALLOWED_DETAIL,
        action: AgentRunAction::ChooseAgentAccess(RepositoryAgentChoice::NotAllowed),
    },
];

impl AgentsView {
    pub(super) fn start_question_modal(
        &self,
        on_action: &ActionHandler<AgentRunAction>,
    ) -> Option<AnyElement> {
        match self.start_question.question()? {
            AgentStartQuestion::Choice => Some(agent_access_modal(
                AgentAccessModal {
                    selector: AGENT_ACCESS_CHOICE_MODAL_SELECTOR,
                    title: copy::AGENT_ACCESS_CHOICE_TITLE,
                    body: None,
                    options: &CHOICE_OPTIONS,
                    note: None,
                    close_label: copy::AGENT_ACCESS_CHOICE_CLOSE,
                    focus: &self.question_focus,
                },
                on_action,
                AgentRunAction::CancelStartQuestion,
            )),
            AgentStartQuestion::Fork { head_commit } => {
                let options = [AgentAccessOption {
                    id: AGENT_ACCESS_FORK_RUN_ID,
                    label: copy::AGENT_ACCESS_FORK_RUN,
                    detail: "",
                    action: AgentRunAction::ConfirmForkRun,
                }];
                Some(agent_access_modal(
                    AgentAccessModal {
                        selector: AGENT_ACCESS_FORK_MODAL_SELECTOR,
                        title: copy::AGENT_ACCESS_FORK_TITLE,
                        body: Some(copy::agent_access_fork_body(&short_oid(head_commit)).into()),
                        options: &options,
                        note: None,
                        close_label: copy::AGENT_ACCESS_FORK_CLOSE,
                        focus: &self.question_focus,
                    },
                    on_action,
                    AgentRunAction::CancelStartQuestion,
                ))
            }
        }
    }

    pub(super) fn answer_agent_access(
        &mut self,
        choice: RepositoryAgentChoice,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.repository.clone() else {
            self.start_question.cancel();
            return;
        };
        let work = self.runs_backend.set_repository_choice(path, choice);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_SAVING_AGENT_ACCESS),
                copy::AGENT_ACCESS_SAVE_FAILED,
                copy::AGENT_ACCESS_GROUP,
            ),
            work,
            |view, (), cx| view.retry_pending_start(cx),
            cx,
        );
    }

    pub(super) fn confirm_fork_run(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(AgentStartQuestion::Fork { head_commit })) =
            (self.repository.clone(), self.start_question.question().cloned())
        else {
            self.start_question.cancel();
            return;
        };
        let work = self.runs_backend.confirm_fork_run(path, head_commit);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_SAVING_AGENT_ACCESS),
                copy::AGENT_ACCESS_SAVE_FAILED,
                copy::AGENT_ACCESS_GROUP,
            ),
            work,
            |view, (), cx| view.retry_pending_start(cx),
            cx,
        );
    }

    pub(super) fn retry_pending_start(&mut self, cx: &mut Context<Self>) {
        match self.start_question.take_retry() {
            Some(PendingAgentStart::Submit { path, submission }) => {
                if let Some(draft) = self.task.as_mut() {
                    draft.set_pending(true);
                }
                self.perform_submit(path, submission, false, cx);
            }
            Some(PendingAgentStart::Rerun { run_id }) => {
                self.rerun_pending = true;
                self.perform_rerun(run_id, false, cx);
            }
            None => {}
        }
    }
}
