use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity};
use shared_errors::{Error, SettingsEditRejection};
use workspace_runtime::signing_rows::{self, SigningKey};

use super::{AppShell, ShellPage};
use crate::copy;
use crate::jobs::{JobTracking, spawn_tracked_with};
use crate::model::{IdentityAction, IdentityForm, IdentityScope};
use crate::organisms::commit_identity_modal;
use crate::runtime::is_remote_path;
use crate::views::{RepositoryView, bind};

pub(super) struct IdentityDialog {
    form: IdentityForm,
    repository: Option<PathBuf>,
    view: Option<Entity<RepositoryView>>,
}

impl AppShell {
    pub(super) fn open_commit_identity(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let shown = self.shown_page() == ShellPage::Workspace;
        let view = self.repository_view().filter(|_| shown).cloned();
        let open = self.open_path().filter(|_| view.is_some());
        let remote = open.is_some_and(is_remote_path);
        let repository = open.filter(|_| !remote).map(Path::to_path_buf);
        let opened = repository.clone();
        let chosen = view.as_ref().and_then(|view| view.read(cx).chosen_author());
        let shown_remotely =
            view.as_ref().filter(|_| remote).and_then(|view| view.read(cx).configured_author());
        let shown = chosen.or(shown_remotely);
        let loading = cx.background_spawn(async move {
            let current = if remote {
                Default::default()
            } else {
                signing_rows::current_identity(opened.as_deref())?
            };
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
                Ok(((everywhere, effective), addresses)) => {
                    let mut form =
                        IdentityForm::new(everywhere, effective, view.is_some(), remote, addresses);
                    if let Some(shown) = shown {
                        form.show(shown);
                    }
                    shell.identity_dialog = Some(IdentityDialog { form, repository, view });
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
            IdentityAction::Scope(scope) => dialog.form.choose(scope),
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
            IdentityScope::Repository => {
                let Some(path) = dialog.repository.clone() else {
                    let reason = SettingsEditRejection::NoRepository;
                    let error =
                        Error::SettingsEdit { key: SigningKey::UserName.config_key(), reason };
                    return self.report(copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED, error, cx);
                };
                Some(path)
            }
            IdentityScope::Commit => {
                if let Some(view) = view {
                    view.update(cx, |view, cx| view.use_commit_author(identity, cx));
                }
                self.identity_dialog = None;
                return;
            }
        };
        let saved = dialog.view.clone();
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
                    if let Some(view) = saved.or_else(|| shell.repository_view().cloned()) {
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
