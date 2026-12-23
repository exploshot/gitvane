use std::path::Path;

use gitvane_core::agent_run_choice_copy::{
    AGENT_RUN_CHOICE_MICROVM_TEXT, AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
    AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT, agent_run_fork_confirmation_prompt,
};
use gpui::{AnyElement, Context, SharedString};
use shared_types::RepositoryAgentChoice;
use shared_types::account_registry::KeyAccountUse;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::element_ids::{
    ACCOUNT_PREFERENCE_ALLOW_ID, ACCOUNT_PREFERENCE_DENY_ID, ACCOUNT_PREFERENCE_KEY_FIRST_ID,
    ACCOUNT_PREFERENCE_MODAL_SELECTOR, ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_ID,
    ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_ID, AGENT_ACCESS_CHOICE_MODAL_SELECTOR,
    AGENT_ACCESS_FORK_MODAL_SELECTOR, AGENT_ACCESS_FORK_RUN_ID, AGENT_ACCESS_IN_MICRO_VM_ID,
    AGENT_ACCESS_NOT_ALLOWED_ID, AGENT_ACCESS_ON_THIS_COMPUTER_ID,
};
use crate::model::{
    AgentRunAction, AgentStartQuestion, PendingAgentStart, repository_name, short_oid,
};
use crate::organisms::{AgentAccessModal, AgentAccessOption, agent_access_modal};

const CHOICE_OPTIONS: [AgentAccessOption<AgentRunAction>; 3] = [
    AgentAccessOption {
        id: AGENT_ACCESS_ON_THIS_COMPUTER_ID,
        label: copy::AGENT_ACCESS_ON_THIS_COMPUTER_LABEL,
        detail: AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT,
        action: AgentRunAction::ChooseAgentAccess(RepositoryAgentChoice::OnThisComputer),
    },
    AgentAccessOption {
        id: AGENT_ACCESS_IN_MICRO_VM_ID,
        label: copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
        detail: AGENT_RUN_CHOICE_MICROVM_TEXT,
        action: AgentRunAction::ChooseAgentAccess(RepositoryAgentChoice::InMicroVm),
    },
    AgentAccessOption {
        id: AGENT_ACCESS_NOT_ALLOWED_ID,
        label: copy::AGENT_ACCESS_NOT_ALLOWED_LABEL,
        detail: AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
        action: AgentRunAction::ChooseAgentAccess(RepositoryAgentChoice::NotAllowed),
    },
];

const ACCOUNT_PREFERENCE_BOTH_OPTIONS: [AgentAccessOption<AgentRunAction>; 3] = [
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_ID,
        label: copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_LABEL,
        detail: copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_DETAIL,
        action: AgentRunAction::ChooseAccountPreference(KeyAccountUse::WhenNeeded),
    },
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_ID,
        label: copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_LABEL,
        detail: copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_DETAIL,
        action: AgentRunAction::ChooseAccountPreference(KeyAccountUse::OnlyWhenChosen),
    },
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_KEY_FIRST_ID,
        label: copy::ACCOUNT_PREFERENCE_KEY_FIRST_LABEL,
        detail: copy::ACCOUNT_PREFERENCE_KEY_FIRST_DETAIL,
        action: AgentRunAction::ChooseAccountPreference(KeyAccountUse::First),
    },
];

const ACCOUNT_PREFERENCE_SOLO_OPTIONS: [AgentAccessOption<AgentRunAction>; 2] = [
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_ALLOW_ID,
        label: copy::ACCOUNT_PREFERENCE_ALLOW_LABEL,
        detail: "",
        action: AgentRunAction::ChooseAccountPreference(KeyAccountUse::WhenNeeded),
    },
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_DENY_ID,
        label: copy::ACCOUNT_PREFERENCE_DENY_LABEL,
        detail: "",
        action: AgentRunAction::ChooseAccountPreference(KeyAccountUse::OnlyWhenChosen),
    },
];

impl AgentsView {
    pub(super) fn start_question_modal(
        &self,
        on_action: &ActionHandler<AgentRunAction>,
    ) -> Option<AnyElement> {
        let repository_label = self
            .start_question
            .pending_path()
            .and_then(repository_name)
            .map(copy::agent_access_repository);
        match self.start_question.question()? {
            AgentStartQuestion::Choice => Some(agent_access_modal(
                AgentAccessModal {
                    selector: AGENT_ACCESS_CHOICE_MODAL_SELECTOR,
                    title: copy::AGENT_ACCESS_CHOICE_TITLE,
                    body: repository_label.map(SharedString::from),
                    options: &CHOICE_OPTIONS,
                    close_label: copy::AGENT_ACCESS_CHOICE_CLOSE,
                    focus: &self.question_focus.trap,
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
                let prompt = agent_run_fork_confirmation_prompt(&short_oid(head_commit));
                let body = match repository_label {
                    Some(label) => format!("{label}{}{prompt}", copy::AGENT_RUNS_SEPARATOR),
                    None => prompt,
                };
                Some(agent_access_modal(
                    AgentAccessModal {
                        selector: AGENT_ACCESS_FORK_MODAL_SELECTOR,
                        title: copy::AGENT_ACCESS_FORK_TITLE,
                        body: Some(body.into()),
                        options: &options,
                        close_label: copy::AGENT_ACCESS_FORK_CLOSE,
                        focus: &self.question_focus.trap,
                    },
                    on_action,
                    AgentRunAction::CancelStartQuestion,
                ))
            }
            AgentStartQuestion::AccountPreference(question) => {
                let options: &[AgentAccessOption<AgentRunAction>] = if question.has_subscription {
                    &ACCOUNT_PREFERENCE_BOTH_OPTIONS
                } else {
                    &ACCOUNT_PREFERENCE_SOLO_OPTIONS
                };
                let prompt = if question.has_subscription {
                    copy::ACCOUNT_PREFERENCE_BOTH_BODY
                } else {
                    copy::ACCOUNT_PREFERENCE_SOLO_BODY
                };
                Some(agent_access_modal(
                    AgentAccessModal {
                        selector: ACCOUNT_PREFERENCE_MODAL_SELECTOR,
                        title: copy::ACCOUNT_PREFERENCE_TITLE,
                        body: Some(prompt.into()),
                        options,
                        close_label: copy::ACCOUNT_PREFERENCE_CLOSE,
                        focus: &self.question_focus.trap,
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
        let Some(path) = self.start_question.pending_path().map(Path::to_path_buf) else {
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
            move |view, (), cx| {
                if view.runs.set_repository_choice(Some(choice)) {
                    view.repository_choice_changed(cx);
                }
                view.retry_pending_start(cx);
            },
            cx,
        );
    }

    pub(super) fn confirm_fork_run(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(AgentStartQuestion::Fork { head_commit })) = (
            self.start_question.pending_path().map(Path::to_path_buf),
            self.start_question.question().cloned(),
        ) else {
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

    pub(super) fn answer_account_preference(
        &mut self,
        key_account_use: KeyAccountUse,
        cx: &mut Context<Self>,
    ) {
        let Some(AgentStartQuestion::AccountPreference(question)) =
            self.start_question.question().cloned()
        else {
            self.start_question.cancel();
            return;
        };
        let work = self.runs_backend.set_account_preference(question.key_accounts, key_account_use);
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
                self.continue_submit(path, submission, cx);
            }
            Some(PendingAgentStart::Rerun { run_id, .. }) => {
                self.rerun_pending = true;
                self.perform_rerun(run_id, cx);
            }
            Some(PendingAgentStart::Inspect { .. }) | None => {}
        }
    }
}
