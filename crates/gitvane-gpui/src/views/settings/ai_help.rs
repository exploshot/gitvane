use std::rc::Rc;

use gpui::{Context, Div};
use shared_types::account_registry::AccountProfile;
use shared_types::ai_help::AiHelpSettings;
use tokio::sync::watch;

use super::{SettingsView, report_to};
use crate::copy;
use crate::jobs::{JobCanceller, JobTracking, spawn_tracked_with};
use crate::messages::MessageKind;
use crate::model::{AiHelpAction, AiHelpForm, ManagedCommand, ManagedPage, ManagementConfirmation};
use crate::organisms::{AiHelpView, ai_help_section};
use gitvane_core::ai_help::AiHelpConsentRecord;

#[derive(Default)]
pub(super) struct AiHelpState {
    form: AiHelpForm,
    saved: AiHelpSettings,
    loading: bool,
    accounts: Vec<AccountProfile>,
    accounts_loaded: bool,
    consents: Vec<AiHelpConsentRecord>,
    consents_loaded: bool,
    discovered_models: Vec<String>,
    finding: bool,
    testing: bool,
    test_line: Option<String>,
    test_failed: bool,
}

impl SettingsView {
    pub(super) fn refresh_ai_help(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.ai_help.loading {
            return;
        }
        self.ai_help.loading = true;
        let overview = backend.ai_help_overview();
        self.spawn_tracked(copy::JOB_LOADING_AI_HELP, overview, cx, |view, outcome, cx| {
            view.ai_help.loading = false;
            match outcome {
                Ok(overview) => {
                    view.messages.update(cx, |messages, cx| {
                        messages.dismiss_group(copy::AI_HELP_LOAD_GROUP, cx)
                    });
                    view.ai_help.form = AiHelpForm::from_settings(&overview.status.settings);
                    view.ai_help.saved = overview.status.settings;
                    view.ai_help.accounts = overview.accounts;
                    view.ai_help.accounts_loaded = true;
                    view.ai_help.consents = overview.consents;
                    view.ai_help.consents_loaded = true;
                }
                Err(error) => report_to(
                    &view.messages,
                    copy::AI_HELP_LOAD_GROUP,
                    MessageKind::SettingsFailed,
                    None,
                    copy::AI_HELP_LOAD_FAILED,
                    error.to_string(),
                    cx,
                ),
            }
        });
    }

    pub(super) fn ai_help_body(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_help;
        let view = AiHelpView {
            form: &state.form,
            accounts: &state.accounts,
            accounts_loaded: state.accounts_loaded,
            discovered_models: &state.discovered_models,
            finding: state.finding,
            testing: state.testing,
            test_line: state.test_line.as_deref(),
            test_failed: state.test_failed,
            consents: &state.consents,
            consents_loaded: state.consents_loaded,
            dirty: !state.form.matches_settings(&state.saved),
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
            AiHelpAction::PickDiscoveredModel(model) => {
                self.ai_help.form.apply_discovered_model(model)
            }
            AiHelpAction::Find => return self.find_local_ai_help(cx),
            AiHelpAction::Test => return self.test_ai_help(cx),
            AiHelpAction::Save => return self.save_ai_help(cx),
            AiHelpAction::BeginRevoke(directory) => {
                self.engine.begin_revoke(
                    ManagementConfirmation::revoke_ai_help_consent(directory.clone()),
                    ManagedCommand::RevokeAiHelpConsent(directory),
                );
            }
            AiHelpAction::OpenModelProviders => {
                return self.select_managed(ManagedPage::ModelProviders, cx);
            }
        }
        cx.notify();
    }

    fn save_ai_help(&mut self, cx: &mut Context<Self>) {
        match self.ai_help.form.submit() {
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
        if self.ai_help.finding {
            return;
        }
        self.ai_help.finding = true;
        let (sender, receiver) = watch::channel(false);
        let canceller: JobCanceller = Rc::new(move |_, _| {
            let _ = sender.send(true);
        });
        let finding = backend.ai_help_find_local(receiver);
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
                match outcome {
                    Ok(Some(found)) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::AI_HELP_FIND_GROUP, cx)
                        });
                        view.ai_help.form.apply_local_discovery(found.address);
                        view.ai_help.discovered_models = found.models;
                    }
                    Ok(None) => report_to(
                        &messages,
                        copy::AI_HELP_FIND_GROUP,
                        MessageKind::SettingsFailed,
                        None,
                        copy::AI_HELP_FIND_FAILED,
                        copy::AI_HELP_FIND_NONE_FOUND.to_owned(),
                        cx,
                    ),
                    Err(error) => report_to(
                        &messages,
                        copy::AI_HELP_FIND_GROUP,
                        MessageKind::SettingsFailed,
                        None,
                        copy::AI_HELP_FIND_FAILED,
                        error.to_string(),
                        cx,
                    ),
                }
            },
        );
    }

    fn test_ai_help(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.ai_help.testing {
            return;
        }
        self.ai_help.testing = true;
        self.ai_help.test_line = None;
        self.ai_help.test_failed = false;
        let (sender, receiver) = watch::channel(false);
        let canceller: JobCanceller = Rc::new(move |_, _| {
            let _ = sender.send(true);
        });
        let testing = backend.ai_help_test(receiver);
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
                match outcome {
                    Ok(answer) => {
                        view.messages.update(cx, |messages, cx| {
                            messages.dismiss_group(copy::AI_HELP_TEST_GROUP, cx)
                        });
                        view.ai_help.test_line = Some(copy::ai_help_test_result(
                            &answer.model,
                            answer.elapsed_ms,
                            answer.paid,
                            answer.local,
                        ));
                        view.ai_help.test_failed = false;
                    }
                    Err(error) => {
                        view.ai_help.test_line = None;
                        view.ai_help.test_failed = true;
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
