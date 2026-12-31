use crate::element_ids;
use crate::messages::{MessageCentre, dismiss_group};
use crate::views::bind;
use std::rc::Rc;
use texts::Caption;

use gpui::{AnyElement, App, AsyncApp, Context, Div, Entity, IntoElement, Task, WeakEntity};
use shared_types::account_registry::AccountProfile;
use shared_types::ai_help::{AiHelpProblem, AiHelpSettings};
use std::time::Duration;
use tokio::sync::watch;

use super::{SettingsView, report_settings_failure};
use crate::copy;
use crate::jobs::{JobCanceller, JobTracking, is_cancelled, spawn_tracked_with};
use crate::model::{
    AiHelpAction, AiHelpDiscovery, AiHelpForm, AiHelpLoad, ManagedCommand, ManagedPage,
    ManagementConfirmation,
};
use crate::organisms::{AiHelpView, ai_help_save_row, ai_help_section};
use gitvane_core::ai_help::AiHelpConsents;

const AI_HELP_CHANGE_WAIT: Duration = Duration::from_secs(30);
const AI_HELP_WATCH_RETRY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct AiHelpState {
    form: AiHelpForm,
    saved: AiHelpSettings,
    load: AiHelpLoad,
    problem: Option<AiHelpProblem>,
    loading: bool,
    reload_pending: bool,
    watch: Option<Task<()>>,
    accounts: Vec<AccountProfile>,
    consents: Option<AiHelpConsents>,
    discovered_models: Vec<String>,
    finding: bool,
    testing: bool,
    meaning: Option<shared_types::CodeMeaningChoice>,
    meaning_busy: bool,
    meaning_models: Vec<String>,
    meaning_menu: bool,
}

fn report_search(
    messages: &Entity<MessageCentre>,
    summary: impl Into<Caption>,
    detail: String,
    cx: &mut App,
) {
    let summary: Caption = summary.into();
    report_settings_failure(messages, element_ids::AI_HELP_FIND_GROUP, None, summary, detail, cx);
}

impl SettingsView {
    fn watch_ai_help(&mut self, cx: &mut Context<Self>) {
        if self.ai_help.watch.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mut changes = backend.profile_changes();
        self.ai_help.watch =
            Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                loop {
                    match backend.profile_changed_within(changes, AI_HELP_CHANGE_WAIT).await {
                        Ok((held, changed)) => {
                            changes = held;
                            if this
                                .update(cx, |view, cx| {
                                    if changed && view.managed_page() == Some(ManagedPage::AiHelp) {
                                        view.refresh_ai_help(cx);
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Err(error) => {
                            if this
                                .update(cx, |view, cx| {
                                    report_settings_failure(
                                        &view.messages,
                                        element_ids::AI_HELP_LOAD_GROUP,
                                        None,
                                        copy::AI_HELP_LOAD_FAILED,
                                        error.to_string(),
                                        cx,
                                    )
                                })
                                .is_err()
                            {
                                return;
                            }
                            cx.background_executor().timer(AI_HELP_WATCH_RETRY).await;
                            changes = backend.profile_changes();
                            if this.update(cx, |view, cx| view.refresh_ai_help(cx)).is_err() {
                                return;
                            }
                        }
                    }
                }
            }));
    }

    pub(super) fn refresh_ai_help(&mut self, cx: &mut Context<Self>) {
        self.watch_ai_help(cx);
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.ai_help.loading {
            self.ai_help.reload_pending = true;
            return;
        }
        self.ai_help.loading = true;
        let saved = self.ai_help.saved.clone();
        let overview = backend.ai_help_overview();
        self.spawn_tracked(
            copy::JOB_LOADING_AI_HELP.as_str(),
            overview,
            cx,
            move |view, outcome, cx| {
                view.ai_help.loading = false;
                if saved != view.ai_help.saved {
                    view.ai_help.reload_pending = false;
                    view.refresh_ai_help(cx);
                    return;
                }
                match outcome {
                    Ok(overview) => {
                        dismiss_group(&view.messages, element_ids::AI_HELP_LOAD_GROUP, cx);
                        let discovery_address = view.ai_help.form.address.trim().to_owned();
                        let discovery_choice = view.ai_help.form.choice;
                        view.ai_help.form.reload(&view.ai_help.saved, &overview.status.settings);
                        if discovery_choice != view.ai_help.form.choice
                            || discovery_address != view.ai_help.form.address.trim()
                        {
                            view.ai_help.discovered_models.clear();
                            view.ai_help.form.model_menu = None;
                        }
                        view.ai_help.saved = overview.status.settings;
                        view.ai_help.accounts = overview.accounts;
                        view.ai_help.consents = Some(overview.consents);
                        view.ai_help.meaning = overview.meaning;
                        view.ai_help.problem = overview.status.problem;
                        view.ai_help.load = AiHelpLoad::Loaded;
                    }
                    Err(error) => {
                        if view.ai_help.load == AiHelpLoad::Loading {
                            view.ai_help.load = AiHelpLoad::Failed;
                        }
                        report_settings_failure(
                            &view.messages,
                            element_ids::AI_HELP_LOAD_GROUP,
                            None,
                            copy::AI_HELP_LOAD_FAILED,
                            error.to_string(),
                            cx,
                        )
                    }
                }
                if std::mem::take(&mut view.ai_help.reload_pending) {
                    view.refresh_ai_help(cx);
                }
            },
        );
    }

    pub(super) fn ai_help_saved(&mut self, settings: &AiHelpSettings) {
        self.ai_help.form.mark_saved();
        self.ai_help.saved = settings.clone();
        self.ai_help.problem = None;
        self.ai_help.load = AiHelpLoad::Loaded;
    }

    pub(super) fn ai_help_body(&self, cx: &mut Context<Self>) -> Div {
        ai_help_section(&self.ai_help_view(), &bind(&cx.entity(), Self::ai_help_action))
    }

    pub(super) fn ai_help_actions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        ai_help_save_row(&self.ai_help_view(), &bind(&cx.entity(), Self::ai_help_action))
            .map(IntoElement::into_any_element)
    }

    fn ai_help_view(&self) -> AiHelpView<'_> {
        let state = &self.ai_help;
        AiHelpView {
            form: &state.form,
            accounts: &state.accounts,
            load: state.load,
            problem: state.problem,
            discovered_models: &state.discovered_models,
            finding: state.finding,
            testing: state.testing,
            test_line: state.form.test_line.as_deref(),
            test_failed: state.form.test_failed,
            consents: state.consents.as_ref(),
            meaning: state
                .meaning
                .as_ref()
                .filter(|choice| choice.service == state.saved.service)
                .map(|choice| choice.model.as_str()),
            meaning_busy: state.meaning_busy,
            meaning_models: &state.meaning_models,
            meaning_menu: state.meaning_menu,
            dirty: state.load == AiHelpLoad::Failed || !state.form.matches_settings(&state.saved),
        }
    }

    pub fn ai_help_action(&mut self, action: AiHelpAction, cx: &mut Context<Self>) {
        if matches!(
            &action,
            AiHelpAction::SetChoice(_)
                | AiHelpAction::Edit(crate::model::AiHelpFormField::Address, _)
        ) {
            self.ai_help.discovered_models.clear();
            self.ai_help.form.model_menu = None;
        }
        match action {
            AiHelpAction::SetChoice(choice) => self.ai_help.form.set_choice(choice),
            AiHelpAction::SetServiceMenu(open) => self.ai_help.form.service_menu = open,
            AiHelpAction::SetAccount(account) => self.ai_help.form.set_account(account),
            AiHelpAction::SetAccountMenu(open) => self.ai_help.form.account_menu = open,
            AiHelpAction::SetPerFunction(per_function) => {
                self.ai_help.form.set_per_function(per_function)
            }
            AiHelpAction::SetAssignmentMenu(open) => self.ai_help.form.assignment_menu = open,
            AiHelpAction::Edit(field, text) => self.ai_help.form.set_text(field, text),
            AiHelpAction::SetModelMenu(field) => self.ai_help.form.model_menu = field,
            AiHelpAction::PickDiscoveredModel(field, model) => {
                self.ai_help.form.set_text(field, model);
                self.ai_help.form.model_menu = None;
            }
            AiHelpAction::CheckAddress | AiHelpAction::Find => return self.find_local_ai_help(cx),
            AiHelpAction::Test => return self.test_ai_help(cx),
            AiHelpAction::SwitchCodeMeaning(true) | AiHelpAction::SetMeaningMenu(true) => {
                return self.list_code_meaning_models(cx);
            }
            AiHelpAction::SwitchCodeMeaning(false) => return self.switch_code_meaning(None, cx),
            AiHelpAction::SetMeaningMenu(false) => self.ai_help.meaning_menu = false,
            AiHelpAction::PickMeaningModel(model) => {
                return self.switch_code_meaning(Some(model), cx);
            }
            AiHelpAction::Save => return self.save_ai_help(cx),
            AiHelpAction::BeginRevoke { id, subject } => self.engine.begin_revoke(
                ManagementConfirmation::revoke_ai_help_consent(subject),
                ManagedCommand::RevokeAiHelpConsent { id },
            ),
            AiHelpAction::OpenModelProviders => {
                return self.select_managed(ManagedPage::ModelProviders, cx);
            }
        }
        cx.notify();
    }

    fn list_code_meaning_models(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.ai_help.meaning_models.clear();
        self.ai_help.meaning_menu = true;
        cx.notify();
        let listing = backend.code_meaning_models();
        let job = copy::JOB_LISTING_CODE_MEANING_MODELS;
        self.spawn_tracked(job.as_str(), listing, cx, |view, outcome, cx| {
            match outcome {
                Ok(models) => view.ai_help.meaning_models = models,
                Err(error) => {
                    view.ai_help.meaning_menu = false;
                    report_settings_failure(
                        &view.messages,
                        element_ids::AI_HELP_LOAD_GROUP,
                        None,
                        copy::CODE_MEANING_LIST_FAILED,
                        error.to_string(),
                        cx,
                    )
                }
            }
            cx.notify();
        });
    }

    fn switch_code_meaning(&mut self, model: Option<String>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.ai_help.meaning_menu = false;
        self.ai_help.meaning_busy = true;
        cx.notify();
        let switching = backend.switch_code_meaning(model);
        self.spawn_tracked(
            copy::JOB_SWITCHING_CODE_MEANING.as_str(),
            switching,
            cx,
            |view, outcome, cx| {
                view.ai_help.meaning_busy = false;
                match outcome {
                    Ok(choice) => view.ai_help.meaning = choice,
                    Err(error) => report_settings_failure(
                        &view.messages,
                        element_ids::AI_HELP_LOAD_GROUP,
                        None,
                        copy::CODE_MEANING_FAILED,
                        error.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            },
        );
    }

    fn save_ai_help(&mut self, cx: &mut Context<Self>) {
        self.ai_help.form.invalidate_test();
        match self.ai_help.form.submit_with_accounts(&self.ai_help.accounts) {
            Ok(command) => {
                dismiss_group(&self.messages, element_ids::AI_HELP_LOAD_GROUP, cx);
                self.run_managed(command, cx);
            }
            Err(refusal) => report_settings_failure(
                &self.messages,
                element_ids::AI_HELP_LOAD_GROUP,
                None,
                refusal.summary(),
                refusal.summary().to_owned(),
                cx,
            ),
        }
    }

    fn find_local_ai_help(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.ai_help.finding
            || self.ai_help.form.choice != crate::model::AiHelpServiceChoice::Local
        {
            return;
        }
        let requested_address = self.ai_help.form.address.trim().to_owned();
        let address =
            if requested_address.is_empty() { None } else { Some(requested_address.clone()) };
        self.ai_help.finding = true;
        let (sender, receiver) = watch::channel(false);
        let cancelled = receiver.clone();
        let canceller: JobCanceller = Rc::new(move |_, _| {
            sender.send_replace(true);
        });
        let finding = backend.ai_help_find_local(address, receiver);
        let messages = self.messages.clone();
        spawn_tracked_with(
            self.jobs.clone(),
            messages.clone(),
            Some(copy::JOB_FINDING_LOCAL_AI_HELP.as_str()),
            JobTracking { canceller: Some(canceller), ..JobTracking::finished() },
            finding,
            cx,
            move |view, outcome, cx| {
                view.ai_help.finding = false;
                match view.ai_help.form.complete_discovery(
                    &requested_address,
                    *cancelled.borrow(),
                    outcome,
                ) {
                    Ok(AiHelpDiscovery::Ignored) => {}
                    Ok(AiHelpDiscovery::Found { models, problems }) => {
                        view.ai_help.discovered_models = models;
                        if problems.is_empty() {
                            dismiss_group(&messages, element_ids::AI_HELP_FIND_GROUP, cx);
                        } else {
                            let lines = copy::ai_help_search_lines(&[], &problems);
                            report_search(&messages, copy::AI_HELP_FIND_FAILED, lines, cx);
                        }
                    }
                    Ok(AiHelpDiscovery::NotFound { silent, problems }) => {
                        let summary = if problems.is_empty() {
                            copy::AI_HELP_FIND_NONE_FOUND
                        } else {
                            copy::AI_HELP_FIND_FAILED
                        };
                        let lines = copy::ai_help_search_lines(&silent, &problems);
                        report_search(&messages, summary, lines, cx);
                    }
                    Err(error) if is_cancelled(&error) => {}
                    Err(error) => {
                        report_search(&messages, copy::AI_HELP_FIND_FAILED, error.to_string(), cx)
                    }
                }
            },
        );
    }

    fn test_ai_help(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.ai_help.testing || !self.ai_help.form.matches_settings(&self.ai_help.saved) {
            return;
        }
        self.ai_help.testing = true;
        self.ai_help.form.invalidate_test();
        let settings = self.ai_help.saved.clone();
        let (sender, receiver) = watch::channel(false);
        let cancelled = receiver.clone();
        let canceller: JobCanceller = Rc::new(move |_, _| {
            sender.send_replace(true);
        });
        let testing = backend.ai_help_test(settings.clone(), receiver);
        let messages = self.messages.clone();
        spawn_tracked_with(
            self.jobs.clone(),
            messages.clone(),
            Some(copy::JOB_TESTING_AI_HELP.as_str()),
            JobTracking { canceller: Some(canceller), ..JobTracking::finished() },
            testing,
            cx,
            move |view, outcome, cx| {
                view.ai_help.testing = false;
                if *cancelled.borrow() {
                    return;
                }
                match outcome {
                    Ok(report) => {
                        if view.ai_help.form.accept_test(
                            &settings,
                            Some(copy::ai_help_test_result(&report)),
                            false,
                        ) {
                            dismiss_group(&view.messages, element_ids::AI_HELP_TEST_GROUP, cx);
                        }
                    }
                    Err(error) if is_cancelled(&error) => {}
                    Err(error) => {
                        view.ai_help.form.accept_test(&settings, None, true);
                        report_settings_failure(
                            &messages,
                            element_ids::AI_HELP_TEST_GROUP,
                            None,
                            copy::AI_HELP_TEST_FAILED,
                            error.to_string(),
                            cx,
                        );
                    }
                }
            },
        );
    }
}
