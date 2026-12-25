use std::rc::Rc;

use gpui::{App, AsyncApp, Context, Div, Entity, Task, WeakEntity};
use shared_types::account_registry::AccountProfile;
use shared_types::ai_help::{AiHelpProblem, AiHelpSettings};
use std::time::Duration;
use tokio::sync::watch;

use super::{SettingsView, report_to};
use crate::copy;
use crate::jobs::{JobCanceller, JobTracking, is_cancelled, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageKind};
use crate::model::{
    AiHelpAction, AiHelpDiscovery, AiHelpForm, AiHelpLoad, ManagedCommand, ManagedPage,
    ManagementConfirmation,
};
use crate::organisms::{AiHelpView, ai_help_section};
use gitvane_core::ai_help::AiHelpConsentRecord;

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
    consents: Option<Vec<AiHelpConsentRecord>>,
    discovered_models: Vec<String>,
    finding: bool,
    testing: bool,
}

fn report_search(
    messages: &Entity<MessageCentre>,
    summary: &'static str,
    detail: String,
    cx: &mut App,
) {
    report_to(
        messages,
        copy::AI_HELP_FIND_GROUP,
        MessageKind::SettingsFailed,
        None,
        summary,
        detail,
        cx,
    );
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
                                    report_to(
                                        &view.messages,
                                        copy::AI_HELP_LOAD_GROUP,
                                        MessageKind::SettingsFailed,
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
        self.spawn_tracked(copy::JOB_LOADING_AI_HELP, overview, cx, move |view, outcome, cx| {
            view.ai_help.loading = false;
            if saved != view.ai_help.saved {
                view.ai_help.reload_pending = false;
                view.refresh_ai_help(cx);
                return;
            }
            match outcome {
                Ok(overview) => {
                    view.messages.update(cx, |messages, cx| {
                        messages.dismiss_group(copy::AI_HELP_LOAD_GROUP, cx)
                    });
                    let discovery_address = view.ai_help.form.address.trim().to_owned();
                    let discovery_choice = view.ai_help.form.choice;
                    view.ai_help.form.reload(&view.ai_help.saved, &overview.status.settings);
                    if discovery_choice != view.ai_help.form.choice
                        || discovery_address != view.ai_help.form.address.trim()
                    {
                        view.ai_help.discovered_models.clear();
                        view.ai_help.form.set_model_menu(None);
                    }
                    view.ai_help.saved = overview.status.settings;
                    view.ai_help.accounts = overview.accounts;
                    view.ai_help.consents = Some(overview.consents);
                    view.ai_help.problem = overview.status.problem;
                    view.ai_help.load = AiHelpLoad::Loaded;
                }
                Err(error) => {
                    if view.ai_help.load == AiHelpLoad::Loading {
                        view.ai_help.load = AiHelpLoad::Failed;
                    }
                    report_to(
                        &view.messages,
                        copy::AI_HELP_LOAD_GROUP,
                        MessageKind::SettingsFailed,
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
        });
    }

    pub(super) fn ai_help_saved(&mut self, settings: &AiHelpSettings) {
        self.ai_help.form.mark_saved();
        self.ai_help.saved = settings.clone();
        self.ai_help.problem = None;
        self.ai_help.load = AiHelpLoad::Loaded;
    }

    pub(super) fn ai_help_body(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_help;
        let view = AiHelpView {
            form: &state.form,
            accounts: &state.accounts,
            load: state.load,
            problem: state.problem,
            discovered_models: &state.discovered_models,
            finding: state.finding,
            testing: state.testing,
            test_line: state.form.test_line.as_deref(),
            test_failed: state.form.test_failed,
            consents: state.consents.as_deref(),
            dirty: state.load == AiHelpLoad::Failed || !state.form.matches_settings(&state.saved),
        };
        ai_help_section(&view, &Self::ai_help_handler(cx))
    }

    fn ai_help_handler(cx: &mut Context<Self>) -> crate::atoms::ActionHandler<AiHelpAction> {
        let entity = cx.entity();
        Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.ai_help_action(action, cx));
        })
    }

    pub fn ai_help_action(&mut self, action: AiHelpAction, cx: &mut Context<Self>) {
        if matches!(
            &action,
            AiHelpAction::SetChoice(_)
                | AiHelpAction::Edit(crate::model::AiHelpFormField::Address, _)
        ) {
            self.ai_help.discovered_models.clear();
            self.ai_help.form.set_model_menu(None);
        }
        match action {
            AiHelpAction::SetChoice(choice) => self.ai_help.form.set_choice(choice),
            AiHelpAction::SetServiceMenu(open) => self.ai_help.form.set_service_menu(open),
            AiHelpAction::SetAccount(account) => self.ai_help.form.set_account(account),
            AiHelpAction::SetAccountMenu(open) => self.ai_help.form.set_account_menu(open),
            AiHelpAction::SetPerFunction(per_function) => {
                self.ai_help.form.set_per_function(per_function)
            }
            AiHelpAction::SetAssignmentMenu(open) => self.ai_help.form.set_assignment_menu(open),
            AiHelpAction::Edit(field, text) => self.ai_help.form.set_text(field, text),
            AiHelpAction::SetModelMenu(field) => self.ai_help.form.set_model_menu(field),
            AiHelpAction::PickDiscoveredModel(field, model) => {
                self.ai_help.form.set_text(field, model);
                self.ai_help.form.set_model_menu(None);
            }
            AiHelpAction::CheckAddress | AiHelpAction::Find => return self.find_local_ai_help(cx),
            AiHelpAction::Test => return self.test_ai_help(cx),
            AiHelpAction::Save => return self.save_ai_help(cx),
            AiHelpAction::BeginRevoke(record) => {
                let service = copy::ai_help_consent_service(
                    &record.address,
                    &record.model,
                    record.account_label.as_deref(),
                );
                self.engine.begin_revoke(
                    ManagementConfirmation::revoke_ai_help_consent(copy::ai_help_consent_subject(
                        &record.repository_directory,
                        &service,
                    )),
                    ManagedCommand::RevokeAiHelpConsent {
                        directory: record.repository_directory,
                        service_identity: record.service_identity,
                    },
                );
            }
            AiHelpAction::OpenModelProviders => {
                return self.select_managed(ManagedPage::ModelProviders, cx);
            }
        }
        cx.notify();
    }

    fn save_ai_help(&mut self, cx: &mut Context<Self>) {
        self.ai_help.form.invalidate_test();
        match self.ai_help.form.submit_with_accounts(&self.ai_help.accounts) {
            Ok(command) => {
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(copy::AI_HELP_LOAD_GROUP, cx)
                });
                self.run_managed(command, cx);
            }
            Err(refusal) => report_to(
                &self.messages,
                copy::AI_HELP_LOAD_GROUP,
                MessageKind::SettingsFailed,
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
            Some(copy::JOB_FINDING_LOCAL_AI_HELP),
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
                            messages.update(cx, |messages, cx| {
                                messages.dismiss_group(copy::AI_HELP_FIND_GROUP, cx)
                            });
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
            Some(copy::JOB_TESTING_AI_HELP),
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
                            view.messages.update(cx, |messages, cx| {
                                messages.dismiss_group(copy::AI_HELP_TEST_GROUP, cx)
                            });
                        }
                    }
                    Err(error) if is_cancelled(&error) => {}
                    Err(error) => {
                        view.ai_help.form.accept_test(&settings, None, true);
                        report_to(
                            &messages,
                            copy::AI_HELP_TEST_GROUP,
                            MessageKind::SettingsFailed,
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
