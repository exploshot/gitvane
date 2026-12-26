use std::rc::Rc;

use gpui::{AnyElement, AsyncApp, Context, Div, IntoElement, SharedString, WeakEntity};
use shared_errors::Result;
use shared_types::{AgentRunId, RepositoryAgentChoice};
use workspace_runtime::tool_permissions::{AgentToolSettings, ToolGroup, ToolPermission};

use super::operations::push_note;
use super::{RepositoryEvent, RepositoryState, RepositoryView};

const GRANTS_MESSAGE_GROUP: &str = "repository-grants";
const INTEGRATIONS_MESSAGE_GROUP: &str = "repository-integrations";
use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::{is_endpoint_unsupported, track};
use crate::messages::{
    MessageKey, MessageKind, MessageSeverity, failure_detail, toast_dropped_pin,
};
use crate::model::{
    CleanupAction, PendingChange, RepositoryHead, RepositorySettingsAction,
    RepositorySettingsContext, RepositorySettingsModel, RepositorySettingsTab,
    ReviewSettingsAction, announce_review_change, repository_name,
};
use crate::molecules::settings_groups;
use crate::organisms::{
    RepositorySettingsHandler, agent_cleanup_group, automatic_review_settings_group,
    lfs_address_group, repository_settings_panel,
};
use crate::picker::{directory_options, picked_paths};
use crate::pull_requests::now_seconds;
use crate::runtime::{RuntimeFuture, is_remote_path};
use crate::views::open_external;
use gitvane_core::agent_run_choice_copy::AGENTS_DOCS_URL;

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
            RepositorySettingsAction::ToggleStructuralMerge => {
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
                Ok(Some(PendingChange::StopActiveAgentRuns)) => {
                    self.spawn_stop_active_agent_runs(cx)
                }
                Ok(Some(PendingChange::DiscardWorktree(run_id))) => self.discard_kept(run_id, cx),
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
            RepositorySettingsAction::SetAgentChoice(choice) => self.set_agent_choice(choice, cx),
            RepositorySettingsAction::Cleanup(action) => self.cleanup_action(action, cx),
            RepositorySettingsAction::OpenAgentsDocs => open_external(
                Ok(Some(AGENTS_DOCS_URL.to_owned())),
                copy::AGENT_ACCESS_DOCS_OPEN_FAILED,
                &self.messages,
                None,
                cx,
            ),
            RepositorySettingsAction::Reviews(action) => self.review_settings_action(action, cx),
            RepositorySettingsAction::SetToolPermission(group, permission) => {
                self.set_tool_permission(group, permission, cx);
            }
            RepositorySettingsAction::ForgetLfsAddress => self.forget_lfs_address(cx),
            RepositorySettingsAction::SetAgentNotes(allowed) => self.set_agent_notes(allowed, cx),
        }
        cx.notify();
    }

    pub(super) fn select_settings_tab(
        &mut self,
        tab: RepositorySettingsTab,
        cx: &mut Context<Self>,
    ) {
        if !self.close_panels(cx) {
            return;
        }
        self.settings.open(tab);
        match tab {
            RepositorySettingsTab::General => {
                self.load_lfs_address(cx);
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
            RepositorySettingsTab::Agents => self.load_agent_access(cx),
            RepositorySettingsTab::Rules => {}
        }
        self.management.close();
    }

    fn load_lfs_address(&mut self, cx: &mut Context<Self>) {
        if !is_remote_path(&self.path) {
            return;
        }
        self.spawn_settings_read(
            copy::JOB_LOADING_SETTINGS,
            copy::LFS_ADDRESS_LOAD_FAILED,
            self.runtime.confirmed_lfs_address(self.path.clone()),
            stored(RepositorySettingsModel::set_lfs_address),
            cx,
        );
    }

    fn forget_lfs_address(&mut self, cx: &mut Context<Self>) {
        self.spawn_settings_read(
            copy::JOB_FORGETTING_LFS_ADDRESS,
            copy::LFS_ADDRESS_FORGET_FAILED,
            self.runtime.forget_lfs_address(self.path.clone()),
            |model, _| {
                model.set_lfs_address(None);
                Ok(())
            },
            cx,
        );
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

    fn load_review_settings(&mut self, cx: &mut Context<Self>) {
        if is_remote_path(&self.path) {
            self.settings.reviews.clear();
            return;
        }
        let reading = self.runtime.review_settings(self.path.clone());
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_SETTINGS, reading, cx, |view, outcome, cx| {
            match outcome {
                Ok(load) => view.settings.reviews.set_load(load),
                Err(error) => {
                    view.settings.reviews.clear();
                    view.report_operation_error(copy::REVIEW_SETTINGS_LOAD_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn review_settings_action(&mut self, action: ReviewSettingsAction, cx: &mut Context<Self>) {
        let save = match self.settings.reviews.apply(action) {
            Ok(Some(save)) => save,
            Ok(None) => return,
            Err(error) => {
                return self.report_operation_error(copy::REVIEW_SETTINGS_SAVE_FAILED, &error, cx);
            }
        };
        let saving = self.runtime.save_repository_review_settings(self.path.clone(), save);
        self.spawn_tracked(copy::JOB_SAVING_REVIEW_SETTINGS, saving, cx, |view, outcome, cx| {
            match outcome {
                Ok(()) => announce_review_change(cx),
                Err(error) => {
                    view.report_operation_error(copy::REVIEW_SETTINGS_SAVE_FAILED, &error, cx);
                    view.load_review_settings(cx);
                }
            }
            cx.notify();
        });
    }

    fn load_agent_access(&mut self, cx: &mut Context<Self>) {
        self.load_review_settings(cx);
        self.load_agent_cleanup(cx);
        let path = self.path.clone();
        let reading = self.runtime.repository_agent_choice(path.clone());
        self.spawn_tracked(copy::JOB_LOADING_SETTINGS, reading, cx, |view, outcome, cx| {
            match outcome {
                Ok(choice) => view.settings.set_agent_choice_loaded(choice),
                Err(error) if is_endpoint_unsupported(&error) => {
                    view.settings.mark_agent_choice_remote()
                }
                Err(error) => {
                    view.report_operation_error(copy::AGENT_ACCESS_LOAD_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
        self.load_tool_permissions(cx);
        let active = self.runtime.repository_active_agent_runs(path);
        self.spawn_tracked(copy::JOB_LOADING_SETTINGS, active, cx, |view, outcome, cx| {
            match outcome {
                Ok(count) => view.settings.set_active_agent_runs(count),
                Err(error) if is_endpoint_unsupported(&error) => {}
                Err(error) => {
                    view.report_operation_error(copy::AGENT_ACCESS_LOAD_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn load_agent_cleanup(&mut self, cx: &mut Context<Self>) {
        if is_remote_path(&self.path) {
            return;
        }
        let reading = self.runtime.agent_cleanup(self.path.clone());
        self.spawn_tracked(copy::JOB_LOADING_CLEANUP, reading, cx, |view, outcome, cx| {
            match outcome.and_then(|loaded| Ok((loaded, now_seconds()?))) {
                Ok(((retention, kept), now)) => {
                    view.settings.cleanup.retention = Some(retention);
                    view.settings.cleanup.loaded_at_seconds = now;
                    view.settings.cleanup.kept = kept;
                    view.measure_kept(cx);
                }
                Err(error) => view.report_operation_error(copy::CLEANUP_LOAD_FAILED, &error, cx),
            }
            cx.notify();
        });
    }

    fn measure_kept(&mut self, cx: &mut Context<Self>) {
        let cancel = self.settings.cleanup.measure();
        let paths = self
            .settings
            .cleanup
            .kept
            .iter()
            .map(|kept| (kept.run_id, kept.path.clone()))
            .collect();
        let measuring = self.runtime.kept_worktree_sizes(paths, cancel);
        self.spawn_tracked(copy::JOB_MEASURING_KEPT, measuring, cx, |view, outcome, cx| {
            match outcome {
                Ok(sizes) => view.settings.cleanup.sizes.extend(sizes),
                Err(error) => view.report_operation_error(copy::CLEANUP_LOAD_FAILED, &error, cx),
            }
            cx.notify();
        });
    }

    fn cleanup_action(&mut self, action: CleanupAction, cx: &mut Context<Self>) {
        match action {
            CleanupAction::Open(run_id) => {
                if let Some(kept) = self.settings.cleanup.worktree(run_id) {
                    cx.emit(RepositoryEvent::Open(kept.path.clone()));
                }
            }
            CleanupAction::AskDiscard(run_id) => self.settings.request_discard(run_id),
            CleanupAction::Days { .. } | CleanupAction::Runs { .. } => {
                let Some(settings) = self.settings.cleanup.step(action) else {
                    return;
                };
                let saving = self.runtime.save_history_retention(settings);
                self.spawn_tracked(copy::JOB_SAVING_CLEANUP, saving, cx, |view, outcome, cx| {
                    if let Err(error) = outcome {
                        view.report_operation_error(copy::CLEANUP_SAVE_FAILED, &error, cx);
                        view.load_agent_cleanup(cx);
                    }
                    cx.notify();
                });
            }
        }
    }

    fn discard_kept(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let discarding = self.runtime.discard_kept_worktree(run_id);
        self.spawn_tracked(copy::JOB_DISCARDING_KEPT, discarding, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report_operation_error(copy::KEPT_DISCARD_FAILED, &error, cx);
            }
            view.load_agent_cleanup(cx);
        });
    }

    fn load_tool_permissions(&mut self, cx: &mut Context<Self>) {
        let revision = self.settings.tool_permissions_revision();
        let reading = self.runtime.repository_tool_settings(self.path.clone());
        self.spawn_tracked(copy::JOB_LOADING_SETTINGS, reading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(permissions) => view.settings.load_tool_permissions(revision, permissions),
                Err(error) if is_endpoint_unsupported(&error) => {}
                Err(error) => {
                    view.report_operation_error(copy::AGENT_TOOLS_LOAD_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn set_tool_permission(
        &mut self,
        group: ToolGroup,
        permission: ToolPermission,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.begin_tool_permission_save() {
            return;
        }
        let saving =
            self.runtime.set_repository_tool_permission(self.path.clone(), group, permission);
        self.save_tool_settings(saving, cx);
    }

    fn set_agent_notes(&mut self, allowed: bool, cx: &mut Context<Self>) {
        if !self.settings.begin_tool_permission_save() {
            return;
        }
        let saving = self.runtime.set_repository_agent_notes(self.path.clone(), allowed);
        self.save_tool_settings(saving, cx);
    }

    fn save_tool_settings(
        &mut self,
        saving: RuntimeFuture<AgentToolSettings>,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(copy::JOB_SAVING_AGENT_ACCESS, saving, cx, |view, outcome, cx| {
            match outcome {
                Ok(permissions) => view.settings.finish_tool_permission_save(Some(permissions)),
                Err(error) => {
                    view.settings.finish_tool_permission_save(None);
                    view.report_operation_error(copy::AGENT_TOOLS_SAVE_FAILED, &error, cx);
                    view.load_tool_permissions(cx);
                }
            }
            cx.notify();
        });
    }

    fn set_agent_choice(&mut self, choice: RepositoryAgentChoice, cx: &mut Context<Self>) {
        let saving = self.runtime.set_repository_agent_choice(self.path.clone(), choice);
        self.spawn_tracked(copy::JOB_SAVING_AGENT_ACCESS, saving, cx, move |view, outcome, cx| {
            match outcome {
                Ok(()) => {
                    view.settings.set_agent_choice(choice);
                    view.load_review_settings(cx);
                }
                Err(error) => {
                    view.report_operation_error(copy::AGENT_ACCESS_SAVE_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn spawn_stop_active_agent_runs(&mut self, cx: &mut Context<Self>) {
        let stopping = self.runtime.stop_active_agent_runs(self.path.clone());
        self.spawn_tracked(copy::JOB_STOPPING_AGENT_RUNS, stopping, cx, |view, outcome, cx| {
            match outcome {
                Ok(outcome) => {
                    view.settings.set_active_agent_runs(outcome.failed);
                    if outcome.failed > 0 {
                        view.messages.update(cx, |messages, cx| {
                            messages.push_warning(copy::AGENT_ACCESS_STOP_FAILED, cx)
                        });
                    }
                }
                Err(error) => {
                    view.report_operation_error(copy::AGENT_ACCESS_STOP_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    pub(super) fn spawn_settings_read<T: Send + 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        reading: RuntimeFuture<T>,
        apply: impl FnOnce(&mut RepositorySettingsModel, T) -> Result<()> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_guarded_settings_read(job, failure, reading, apply, |_| false, cx);
    }

    pub(super) fn spawn_guarded_settings_read<T: 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        reading: impl Future<Output = Result<T>> + 'static,
        apply: impl FnOnce(&mut RepositorySettingsModel, T) -> Result<()> + 'static,
        stale: impl FnOnce(&Self) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(job, reading, cx, move |view, outcome, cx| {
            if stale(view) {
                return;
            }
            match outcome {
                Ok(value) => match apply(&mut view.settings, value) {
                    Ok(()) => {
                        view.report_unreadable_grants(cx);
                        view.report_lookup_failures(cx);
                        view.report_identity_changes(cx);
                    }
                    Err(error) => view.report_operation_error(failure, &error, cx),
                },
                Err(error) if is_endpoint_unsupported(&error) => view.settings.mark_unavailable(),
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
            cx.notify();
        });
    }

    fn report_lookup_failures(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = self.settings.take_lookup_report() {
            push_note(&self.messages, copy::TRACKER_PROJECT_LOOKUP_FAILED, Some(detail), cx);
        }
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

    fn report_identity_changes(&mut self, cx: &mut Context<Self>) {
        if let Some(paths) = self.settings.take_identity_change_report() {
            let key = MessageKey {
                group: GRANTS_MESSAGE_GROUP.to_owned(),
                kind: MessageKind::IdentityNotice,
                code: Some(paths.join(copy::DETAIL_SEPARATOR)),
            };
            self.messages.update(cx, |messages, cx| {
                messages.push_keyed_lines_in(
                    key,
                    MessageSeverity::Warning,
                    None,
                    copy::GRANTS_IDENTITY_CHANGED,
                    &paths,
                    cx,
                )
            });
        }
    }

    fn spawn_grant_revocation(&mut self, identity: String, cx: &mut Context<Self>) {
        let revoking = self.runtime.revoke_repository_grant(identity);
        self.spawn_tracked(copy::JOB_REVOKING_GRANT, revoking, cx, move |view, outcome, cx| {
            match outcome {
                Ok(_) => view.load_grants(cx),
                Err(error) => view.report_operation_error(copy::GRANT_REVOKE_FAILED, &error, cx),
            }
            cx.notify();
        });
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
        let body = match self.settings.body(context) {
            Ok(body) => body,
            Err(error) => {
                let key = MessageKey::bare(INTEGRATIONS_MESSAGE_GROUP, MessageKind::SettingsFailed);
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(
                        key,
                        copy::ACCOUNTS_LOAD_FAILED,
                        Some(failure_detail(&error)),
                        cx,
                    )
                });
                None
            }
        };
        let sections = if tab == RepositorySettingsTab::Agents {
            let handler = self.settings_handler(cx);
            let on_review: ActionHandler<ReviewSettingsAction> =
                Rc::new(move |action, cx| handler(RepositorySettingsAction::Reviews(action), cx));
            let handler = self.settings_handler(cx);
            let on_cleanup: ActionHandler<CleanupAction> =
                Rc::new(move |action, cx| handler(RepositorySettingsAction::Cleanup(action), cx));
            let groups: Vec<AnyElement> = [
                automatic_review_settings_group(&self.settings.reviews, &on_review),
                agent_cleanup_group(&self.settings.cleanup, &on_cleanup),
            ]
            .into_iter()
            .flatten()
            .map(IntoElement::into_any_element)
            .collect();
            Some(settings_groups(groups))
        } else if tab == RepositorySettingsTab::General {
            let on_action = self.settings_handler(cx);
            body.as_ref()
                .zip(self.settings.lfs_address_row())
                .map(|(body, row)| lfs_address_group(&row, body.row_count(), &on_action))
        } else {
            body.as_ref().and_then(|body| self.integrations_sections(body.row_count(), cx))
        };
        Some(repository_settings_panel(
            tab,
            repository_name(&self.path).map(SharedString::from),
            body.as_ref(),
            self.settings.confirmation(),
            sections,
            &self.settings_handler(cx),
        ))
    }

    fn authorize_grant(&mut self, cx: &mut Context<Self>) {
        self.settings.set_authorizing(true);
        let picked = cx.prompt_for_paths(directory_options(copy::REPO_SETTINGS_AUTHORIZE_PROMPT));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let chosen = picked_paths(picked, &messages, cx).await.into_iter().next();
            let outcome = match chosen {
                Some(path) => {
                    let granting = runtime.authorize_repository(path);
                    let outcome =
                        track(&jobs, &messages, copy::JOB_AUTHORIZING_GRANT, granting, cx).await;
                    runtime.refresh_recents();
                    if let Ok((_, dropped)) = &outcome {
                        toast_dropped_pin(dropped.clone(), &messages, cx);
                    }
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
        Self::bind(&cx.entity(), Self::settings_action)
    }
}
