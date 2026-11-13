use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, AsyncApp, Context, Div, WeakEntity, Window, div};
use shared_errors::Result;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::track;
use crate::model::{
    ManagementTab, PendingChange, RepositoryHead, RepositorySettingsAction,
    RepositorySettingsContext, RepositorySettingsModel, RepositorySettingsTab,
};
use crate::organisms::{
    RepositorySettingsHandler, management_confirmation, management_section,
    repository_settings_panel,
};
use crate::runtime::RuntimeFuture;

pub(super) fn stored<T>(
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
            RepositorySettingsAction::ConfirmRevoke => match self.settings.confirm_revoke() {
                Some(PendingChange::Revoke(identity)) => self.spawn_grant_revocation(identity, cx),
                Some(PendingChange::Disconnect(remote)) => self.disconnect_remote(&remote, cx),
                Some(PendingChange::RemoveTracker(id)) => self.remove_tracker(&id, cx),
                None => {}
            },
            RepositorySettingsAction::CancelRevoke => self.settings.cancel_revoke(),
            RepositorySettingsAction::ConnectRemote(remote) => self.connect_remote(&remote, cx),
            RepositorySettingsAction::DisconnectRemote(remote) => {
                self.settings.request_disconnect(&remote)
            }
            RepositorySettingsAction::RemoveTracker(id) => {
                self.settings.request_tracker_removal(&id)
            }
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
                self.load_integrations(cx);
            }
            RepositorySettingsTab::Access => self.load_grants(cx),
            RepositorySettingsTab::Rules | RepositorySettingsTab::Submodules => {}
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

    pub(super) fn spawn_settings_read<T: Send + 'static>(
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

    pub(super) fn settings_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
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
            self.integrations_sections(cx).or_else(|| self.submodule_sections(window, cx)),
            &self.settings_handler(cx),
        ))
    }

    fn submodule_sections(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.settings.tab() != Some(RepositorySettingsTab::Submodules) {
            return None;
        }
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let handler = self.management_handler(cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(
                    self.management
                        .confirmation(&data.stashes)
                        .map(|text| management_confirmation(text, &handler)),
                )
                .child(management_section(
                    ManagementTab::Submodules,
                    &self.management.submodules_body(),
                    None,
                    &handler,
                ))
                .child(management_section(
                    ManagementTab::Subtrees,
                    &self.management.subtrees_body(),
                    self.management_form(window, cx),
                    &handler,
                )),
        )
    }

    fn settings_handler(&self, cx: &mut Context<Self>) -> RepositorySettingsHandler {
        let entity = cx.entity();
        Rc::new(move |action: RepositorySettingsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.settings_action(action, cx))
        })
    }
}
