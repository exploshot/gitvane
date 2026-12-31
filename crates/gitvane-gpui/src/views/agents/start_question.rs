use crate::element_ids;
use crate::symbols;
use std::path::Path;

use gitvane_core::agent_run_choice_copy::agent_run_fork_confirmation_prompt;
use gpui::{AnyElement, Context};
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
    AGENT_ACCESS_FORK_MODAL_SELECTOR, AGENT_ACCESS_IN_MICRO_VM_ID, AGENT_ACCESS_NOT_ALLOWED_ID,
    AGENT_ACCESS_ON_THIS_COMPUTER_ID,
};
use crate::model::{
    AgentRunAction, AgentStartQuestion, PendingAgentStart, StartAnswer, account_preference_body,
    repository_name, short_oid,
};
use crate::organisms::{
    AgentAccessModal, AgentAccessOption, agent_access_modal, repository_access_options,
};

const CHOICE_OPTIONS: [AgentAccessOption; 3] = repository_access_options([
    AGENT_ACCESS_ON_THIS_COMPUTER_ID,
    AGENT_ACCESS_IN_MICRO_VM_ID,
    AGENT_ACCESS_NOT_ALLOWED_ID,
]);

const ACCOUNT_PREFERENCE_BOTH_OPTIONS: [AgentAccessOption; 3] = [
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_ID,
        label: copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_LABEL,
        detail: ::texts::Caption::Key(copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_DETAIL),
        answer: StartAnswer::Account(KeyAccountUse::WhenNeeded),
    },
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_ID,
        label: copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_LABEL,
        detail: ::texts::Caption::Key(copy::ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_DETAIL),
        answer: StartAnswer::Account(KeyAccountUse::OnlyWhenChosen),
    },
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_KEY_FIRST_ID,
        label: copy::ACCOUNT_PREFERENCE_KEY_FIRST_LABEL,
        detail: ::texts::Caption::Key(copy::ACCOUNT_PREFERENCE_KEY_FIRST_DETAIL),
        answer: StartAnswer::Account(KeyAccountUse::First),
    },
];

const ACCOUNT_PREFERENCE_SOLO_OPTIONS: [AgentAccessOption; 2] = [
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_ALLOW_ID,
        label: copy::ACCOUNT_PREFERENCE_ALLOW_LABEL,
        detail: ::texts::Caption::Plain(""),
        answer: StartAnswer::Account(KeyAccountUse::WhenNeeded),
    },
    AgentAccessOption {
        id: ACCOUNT_PREFERENCE_DENY_ID,
        label: copy::ACCOUNT_PREFERENCE_DENY_LABEL,
        detail: ::texts::Caption::Plain(""),
        answer: StartAnswer::Account(KeyAccountUse::OnlyWhenChosen),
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
        let picked = self.start_question.picked();
        let mut question = AgentAccessModal {
            selector: AGENT_ACCESS_CHOICE_MODAL_SELECTOR,
            title: copy::AGENT_ACCESS_CHOICE_TITLE,
            body: repository_label,
            options: &CHOICE_OPTIONS,
            picked,
            confirm_label: copy::AGENT_ACCESS_SAVE,
            can_confirm: picked.is_some(),
            focus: &self.question_focus.trap,
            documented: false,
        };
        match self.start_question.question()? {
            AgentStartQuestion::Choice => question.documented = true,
            AgentStartQuestion::Fork { head_commit } => {
                let prompt = agent_run_fork_confirmation_prompt(&short_oid(head_commit));
                question.selector = AGENT_ACCESS_FORK_MODAL_SELECTOR;
                question.title = copy::AGENT_ACCESS_FORK_TITLE;
                question.body = Some(match question.body {
                    Some(label) => format!("{label}{}{prompt}", symbols::DOT_SEPARATOR),
                    None => prompt,
                });
                question.options = &[];
                question.confirm_label = copy::AGENT_ACCESS_FORK_RUN;
                question.can_confirm = true;
            }
            AgentStartQuestion::AccountPreference(preference) => {
                let options: &[AgentAccessOption] = if preference.has_subscription {
                    &ACCOUNT_PREFERENCE_BOTH_OPTIONS
                } else {
                    &ACCOUNT_PREFERENCE_SOLO_OPTIONS
                };
                question.selector = ACCOUNT_PREFERENCE_MODAL_SELECTOR;
                question.title = copy::ACCOUNT_PREFERENCE_TITLE;
                question.body = Some(account_preference_body(preference));
                question.options = options;
            }
        }
        Some(agent_access_modal(question, on_action))
    }

    pub(super) fn confirm_start_answer(&mut self, cx: &mut Context<Self>) {
        match (self.start_question.question(), self.start_question.picked()) {
            (Some(AgentStartQuestion::Choice), Some(StartAnswer::Access(choice))) => {
                self.answer_agent_access(choice, cx)
            }
            (Some(AgentStartQuestion::Fork { .. }), _) => self.confirm_fork_run(cx),
            (
                Some(AgentStartQuestion::AccountPreference(_)),
                Some(StartAnswer::Account(key_account_use)),
            ) => self.answer_account_preference(key_account_use, cx),
            _ => {}
        }
    }

    fn answer_agent_access(&mut self, choice: RepositoryAgentChoice, cx: &mut Context<Self>) {
        let Some(path) = self.start_question.pending_path().map(Path::to_path_buf) else {
            self.start_question.cancel();
            return;
        };
        let at_home = self.repository.as_deref() == Some(path.as_path());
        let work = self.runs_backend.set_repository_choice(path, choice);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_SAVING_AGENT_ACCESS.as_str()),
                copy::AGENT_ACCESS_SAVE_FAILED.as_str(),
                element_ids::AGENT_ACCESS_GROUP,
            ),
            work,
            move |view, (), cx| {
                if !at_home {
                    view.reload_runs(cx);
                } else if view.runs.set_repository_choice(Some(choice)) {
                    view.repository_choice_changed(cx);
                }
                view.model.reset_preflight();
                view.retry_pending_start(cx);
                view.sync_preflight(cx);
            },
            cx,
        );
    }

    fn confirm_fork_run(&mut self, cx: &mut Context<Self>) {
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
                Some(copy::JOB_SAVING_AGENT_ACCESS.as_str()),
                copy::AGENT_ACCESS_SAVE_FAILED.as_str(),
                element_ids::AGENT_ACCESS_GROUP,
            ),
            work,
            |view, (), cx| view.retry_pending_start(cx),
            cx,
        );
    }

    fn answer_account_preference(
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
        let accounts = question.key_accounts.into_iter().map(|account| account.id).collect();
        let work = self.runs_backend.set_account_preference(accounts, key_account_use);
        self.runs_job(
            RunsJob::new(
                Some(copy::JOB_SAVING_AGENT_ACCESS.as_str()),
                copy::AGENT_ACCESS_SAVE_FAILED.as_str(),
                element_ids::AGENT_ACCESS_GROUP,
            ),
            work,
            |view, (), cx| view.retry_pending_start(cx),
            cx,
        );
    }

    pub(super) fn retry_pending_start(&mut self, cx: &mut Context<Self>) {
        match self.start_question.take_retry() {
            Some(PendingAgentStart::Submit { path, submission }) => {
                self.update_task(|draft| draft.set_pending(true));
                self.continue_submit(path, submission, cx);
            }
            Some(PendingAgentStart::Flow { flow_id, version, package, .. }) => {
                self.update_task(|draft| draft.set_pending(true));
                self.start_flow(flow_id, version, package, cx);
            }
            Some(PendingAgentStart::Rerun { run_id, .. }) => {
                self.rerun_pending = true;
                self.perform_rerun(run_id, cx);
            }
            Some(PendingAgentStart::Inspect { .. }) | None => {}
        }
    }
}
