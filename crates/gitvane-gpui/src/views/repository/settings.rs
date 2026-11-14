use std::rc::Rc;

use gpui::{App, AsyncApp, Context, Div, SharedString, WeakEntity, Window};
use shared_errors::Result;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::{
    ManagementTab, PendingChange, RepositoryHead, RepositorySettingsAction,
    RepositorySettingsContext, RepositorySettingsModel, RepositorySettingsTab, repository_name,
};
use crate::organisms::{RepositorySettingsHandler, management_page, repository_settings_panel};
use crate::picker::{directory_options, picked_directories};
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
                Ok(Some(PendingChange::Revoke(identity))) => {
                    self.spawn_grant_revocation(identity, cx)
                }
                Ok(Some(PendingChange::Disconnect(remote))) => self.disconnect_remote(&remote, cx),
                Ok(Some(PendingChange::RemoveTracker(id))) => self.remove_tracker(&id, cx),
                Ok(None) => {}
                Err(error) => {
                    self.report_operation_error(copy::REPO_SETTINGS_CHANGE_FAILED, &error, cx)
                }
            },
            RepositorySettingsAction::CancelRevoke => self.settings.cancel_revoke(),
            RepositorySettingsAction::Authorize => self.authorize_grant(cx),
            RepositorySettingsAction::ConnectRemote(remote) => self.connect_remote(&remote, cx),
            RepositorySettingsAction::DisconnectRemote(remote) => {
                self.settings.request_disconnect(&remote)
            }
            RepositorySettingsAction::EditTracker(id) => self.edit_tracker(&id, cx),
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
                        Ok(value) => match apply(&mut view.settings, value) {
                            Ok(()) => view.report_unreadable_grants(cx),
                            Err(error) => view.report_operation_error(failure, &error, cx),
                        },
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn report_unreadable_grants(&mut self, cx: &mut Context<Self>) {
        if let Some(count) = self.settings.take_unreadable_report() {
            self.messages.update(cx, |messages, cx| {
                messages.push_severity(
                    MessageSeverity::Warning,
                    copy::grants_unreadable(count),
                    None,
                    None,
                    cx,
                )
            });
        }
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
            repository_name(&self.path).map(SharedString::from),
            self.settings.body(context).as_ref(),
            self.settings.confirmation(),
            self.integrations_sections(&data.remotes, cx)
                .or_else(|| self.submodule_sections(window, cx)),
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
        let sections = vec![
            (
                ManagementTab::Submodules,
                self.management.submodules_body(),
                self.submodule_inspector(&handler),
            ),
            (
                ManagementTab::Subtrees,
                self.management.subtrees_body(),
                self.management_form(window, cx),
            ),
        ];
        Some(management_page(
            sections,
            self.management.confirmation(&data.stashes),
            &self.management.consequence_view(),
            &handler,
        ))
    }

    fn authorize_grant(&mut self, cx: &mut Context<Self>) {
        self.settings.set_authorizing(true);
        let picked = cx.prompt_for_paths(directory_options(copy::REPO_SETTINGS_AUTHORIZE_PROMPT));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let chosen = picked_directories(picked, &messages, cx).await.into_iter().next();
            let outcome = match chosen {
                Some(path) => {
                    let granting = runtime.authorize_repository(path);
                    let outcome =
                        track(&jobs, &messages, copy::JOB_AUTHORIZING_GRANT, granting, cx).await;
                    runtime.refresh_recents();
                    Some(outcome)
                }
                None => None,
            };
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.settings.set_authorizing(false);
                    match outcome {
                        Some(Ok(_)) => view.load_grants(cx),
                        Some(Err(error)) => {
                            view.report_operation_error(copy::GRANT_AUTHORIZE_FAILED, &error, cx)
                        }
                        None => {}
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn settings_handler(&self, cx: &mut Context<Self>) -> RepositorySettingsHandler {
        let entity = cx.entity();
        Rc::new(move |action: RepositorySettingsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.settings_action(action, cx))
        })
    }
}
