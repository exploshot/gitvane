use std::rc::Rc;

use gpui::{App, AsyncApp, Context, Div, WeakEntity};
use shared_errors::Result;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::track;
use crate::model::{
    ManagementTab, RepositoryHead, RepositorySettingsAction, RepositorySettingsContext,
    RepositorySettingsModel, RepositorySettingsTab,
};
use crate::organisms::{
    RepositorySettingsHandler, repository_settings_panel, repository_settings_toolbar,
};
use crate::runtime::RuntimeFuture;

fn stored<T>(
    store: fn(&mut RepositorySettingsModel, T),
) -> impl FnOnce(&mut RepositorySettingsModel, T) -> Result<()> {
    move |model, value| {
        store(model, value);
        Ok(())
    }
}

impl RepositoryView {
    pub(super) fn settings_action(
        &mut self,
        action: RepositorySettingsAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            RepositorySettingsAction::Select(tab) => self.select_settings_tab(tab, cx),
            RepositorySettingsAction::Close => {
                self.settings.close();
                self.management.close();
            }
            RepositorySettingsAction::ToggleStructuralMerge
            | RepositorySettingsAction::ToggleOsSandbox => {
                if let Some(operation) = self.settings.toggle_operation(action) {
                    let saving = self.runtime.set_repository_setting(self.path.clone(), operation);
                    self.spawn_settings_read(
                        copy::JOB_SAVING_REPOSITORY_SETTING,
                        copy::SETTING_SAVE_FAILED,
                        saving,
                        stored(RepositorySettingsModel::set_settings),
                        cx,
                    );
                }
            }
            RepositorySettingsAction::RevokeGrant(identity) => {
                let open = self.path.display().to_string();
                if let Err(refusal) = self.settings.request_revoke(&identity, &open) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            RepositorySettingsAction::ConfirmRevoke => {
                if let Some(identity) = self.settings.confirm_revoke() {
                    self.spawn_grant_revocation(identity, cx);
                }
            }
            RepositorySettingsAction::CancelRevoke => self.settings.cancel_revoke(),
        }
        cx.notify();
    }

    fn select_settings_tab(&mut self, tab: RepositorySettingsTab, cx: &mut Context<Self>) {
        self.close_panels();
        self.settings.open(tab);
        match tab {
            RepositorySettingsTab::General | RepositorySettingsTab::Agents => {
                let reading = self.runtime.repository_settings(self.path.clone());
                self.spawn_settings_read(
                    copy::JOB_LOADING_SETTINGS,
                    copy::SETTINGS_LOAD_FAILED,
                    reading,
                    stored(RepositorySettingsModel::set_settings),
                    cx,
                );
            }
            RepositorySettingsTab::Integrations => {
                let reading = self.runtime.provider_accounts();
                self.spawn_settings_read(
                    copy::JOB_LOADING_ACCOUNTS,
                    copy::ACCOUNTS_LOAD_FAILED,
                    reading,
                    stored(RepositorySettingsModel::set_accounts),
                    cx,
                );
            }
            RepositorySettingsTab::Access => self.load_grants(cx),
            RepositorySettingsTab::Rules => {}
            RepositorySettingsTab::Submodules => {
                self.management.open(ManagementTab::Submodules);
                self.load_management(ManagementTab::Submodules, cx);
                return;
            }
        }
        self.management.close();
    }

    fn load_grants(&mut self, cx: &mut Context<Self>) {
        let reading = self.runtime.repository_grants();
        self.spawn_settings_read(
            copy::JOB_LOADING_GRANTS,
            copy::GRANTS_LOAD_FAILED,
            reading,
            RepositorySettingsModel::set_grants,
            cx,
        );
    }

    fn spawn_settings_read<T: Send + 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        reading: RuntimeFuture<T>,
        apply: impl FnOnce(&mut RepositorySettingsModel, T) -> Result<()> + 'static,
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(value) => {
                            if let Err(error) = apply(&mut view.settings, value) {
                                view.report_operation_error(failure, &error, cx);
                            }
                        }
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_grant_revocation(&mut self, identity: String, cx: &mut Context<Self>) {
        let revoking = self.runtime.revoke_repository_grant(identity);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_REVOKING_GRANT, revoking, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(_) => view.load_grants(cx),
                        Err(error) => {
                            view.report_operation_error(copy::GRANT_REVOKE_FAILED, &error, cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn settings_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        repository_settings_toolbar(enabled, &self.settings_handler(cx))
    }

    pub(super) fn settings_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let tab = self.settings.tab()?;
        let path = self.path.display().to_string();
        let context = RepositorySettingsContext {
            path: &path,
            head: match data.current_branch() {
                Some(name) => RepositoryHead::Branch(name),
                None => RepositoryHead::Detached,
            },
            remotes: &data.remotes,
        };
        Some(repository_settings_panel(
            tab,
            self.settings.body(context).as_ref(),
            self.settings.confirmation(),
            &self.settings_handler(cx),
        ))
    }

    fn settings_handler(&self, cx: &mut Context<Self>) -> RepositorySettingsHandler {
        let entity = cx.entity();
        Rc::new(move |action: RepositorySettingsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.settings_action(action, cx))
        })
    }
}
