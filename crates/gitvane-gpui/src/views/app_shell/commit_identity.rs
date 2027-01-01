use std::path::Path;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity};
use shared_errors::Error;
use workspace_runtime::signing_rows;

use super::{AppShell, ShellPage};
use crate::copy;
use crate::jobs::{JobTracking, spawn_tracked_with};
use crate::model::{IdentityAction, IdentityForm, IdentityScope};
use crate::organisms::commit_identity_modal;
use crate::runtime::is_remote_path;
use crate::views::{RepositoryView, bind};

pub(super) struct IdentityDialog {
    form: IdentityForm,
    view: Option<Entity<RepositoryView>>,
}

impl AppShell {
    fn identity_repository(&self) -> Option<&Path> {
        self.open_path().filter(|path| !is_remote_path(path))
    }

    pub(super) fn open_commit_identity(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let shown = self.shown_page() == ShellPage::Workspace;
        let repository = self.identity_repository().filter(|_| shown).map(Path::to_path_buf);
        let view = repository.as_ref().and_then(|_| self.repository_view().cloned());
        let loading = cx.background_spawn(async move {
            let current = signing_rows::current_identity(repository.as_deref())?;
            Ok::<_, Error>((current, signing_rows::noreply_addresses(&store).await?))
        });
        spawn_tracked_with(
            self.dashboard.read(cx).jobs().clone(),
            self.messages.clone(),
            Some(copy::JOB_LOADING_SIGNING),
            JobTracking::finished(),
            loading,
            cx,
            move |shell, outcome, cx| match outcome {
                Ok((current, addresses)) => {
                    let form = IdentityForm::new(current, view.is_some(), addresses);
                    shell.identity_dialog = Some(IdentityDialog { form, view });
                    cx.notify();
                }
                Err(error) => shell.report(copy::SIGNING_LOAD_FAILED, error, cx),
            },
        );
    }

    fn identity_action(&mut self, action: IdentityAction, cx: &mut Context<Self>) {
        let Some(dialog) = self.identity_dialog.as_mut() else {
            return;
        };
        match action {
            IdentityAction::Name(name) => dialog.form.name = name,
            IdentityAction::Email(email) => dialog.form.email = email,
            IdentityAction::Scope(scope) => dialog.form.scope = scope,
            IdentityAction::Cancel => self.identity_dialog = None,
            IdentityAction::Save => self.save_commit_identity(cx),
        }
        cx.notify();
    }

    fn save_commit_identity(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.identity_dialog else {
            return;
        };
        let Some(identity) = dialog.form.identity() else {
            return;
        };
        let view = dialog.view.clone();
        let repository = match dialog.form.scope {
            IdentityScope::Everywhere => None,
            IdentityScope::Repository => self.identity_repository().map(Path::to_path_buf),
            IdentityScope::Commit => {
                if let Some(view) = view {
                    view.update(cx, |view, cx| view.use_commit_author(identity, cx));
                }
                self.identity_dialog = None;
                return;
            }
        };
        let writing = cx.background_spawn(async move {
            signing_rows::write_commit_identity(identity, repository.as_deref())
        });
        spawn_tracked_with(
            self.dashboard.read(cx).jobs().clone(),
            self.messages.clone(),
            Some(copy::JOB_SAVING_SETTING),
            JobTracking::finished(),
            writing,
            cx,
            move |shell, outcome, cx| match outcome {
                Ok(()) => {
                    shell.identity_dialog = None;
                    if let Some(view) = shell.repository_view().cloned() {
                        view.update(cx, |view, cx| view.load_identity(cx));
                    }
                    cx.notify();
                }
                Err(error) => shell.report(copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED, error, cx),
            },
        );
    }

    pub(super) fn commit_identity_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.identity_dialog.as_ref()?;
        let handler = bind(&cx.entity(), Self::identity_action);
        Some(commit_identity_modal(&dialog.form, &handler, &self.identity_focus))
    }
}
