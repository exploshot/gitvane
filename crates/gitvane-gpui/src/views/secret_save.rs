use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitvane_core::password_manager::{find_password_manager, save_secret, vault_choice};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Render, Window, div};
use providers::password_manager::{PasswordManager, SecretItem};
use shared_errors::{Error, PasswordManagerError, Result};
use store::SqlStore;

use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, is_user_cancelled, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::{SecretSaveAction, SecretSaveDialog};
use crate::organisms::secret_save_dialog;
use crate::password_backend::PasswordBackend;

pub struct SecretSaveClosed {
    pub saved: bool,
}

impl EventEmitter<SecretSaveClosed> for SecretSaveView {}

pub struct SecretSaveView {
    backend: PasswordBackend,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    manager: Option<Arc<dyn PasswordManager>>,
    dialog: Option<SecretSaveDialog>,
    focus: FocusHandle,
    focus_pending: bool,
    cancelled: Arc<AtomicBool>,
}

impl SecretSaveView {
    pub fn new(
        backend: PasswordBackend,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            jobs,
            messages,
            manager: None,
            dialog: None,
            focus: cx.focus_handle(),
            focus_pending: false,
            cancelled: Arc::default(),
        }
    }

    pub fn refresh(&self, cx: &mut Context<Self>) {
        let finding = self.backend.run(|directories, _| Ok(find_password_manager(directories)));
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            None,
            JobTracking::finished(),
            finding,
            cx,
            |view, outcome, cx| match outcome {
                Ok(manager) => view.manager = manager,
                Err(error) => view.report(copy::SECRET_SAVE_UNREAD, &error, cx),
            },
        );
    }

    pub fn available(&self) -> bool {
        self.manager.is_some()
    }

    pub fn dialog(&self) -> Option<&SecretSaveDialog> {
        self.dialog.as_ref()
    }

    pub fn open(&mut self, item: SecretItem, cx: &mut Context<Self>) {
        if self.dialog.is_some() || !self.available() {
            return;
        }
        self.dialog = Some(SecretSaveDialog::new(item));
        self.focus_pending = true;
        self.run(
            (copy::JOB_SECRET_SAVE_LOADING, copy::SECRET_SAVE_UNREAD),
            |manager, _, cancelled| manager.accounts(cancelled),
            cx,
            |view, accounts, cx| {
                let single = accounts.len() == 1;
                view.change(|dialog| dialog.accounts = accounts);
                if single {
                    view.choose_account(0, cx);
                }
            },
        );
    }

    fn run<T: Send + 'static>(
        &mut self,
        (label, summary): (&'static str, &'static str),
        work: impl FnOnce(&dyn PasswordManager, &SqlStore, &AtomicBool) -> Result<T> + Send + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let (Some(manager), Some(dialog)) = (self.manager.clone(), self.dialog.as_mut()) else {
            return;
        };
        dialog.busy = true;
        dialog.menu = None;
        let cancelled = Arc::<AtomicBool>::default();
        self.cancelled = Arc::clone(&cancelled);
        let (held, cancelling) = (Arc::clone(&cancelled), Arc::clone(&cancelled));
        let working = self.backend.run(move |_, store| work(manager.as_ref(), store, &held));
        let tracking = JobTracking {
            canceller: Some(Rc::new(move |_, _: &mut App| {
                cancelling.store(true, Ordering::Release)
            })),
            ..JobTracking::finished()
        };
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            Some(label),
            tracking,
            working,
            cx,
            move |view, outcome, cx| {
                if !Arc::ptr_eq(&view.cancelled, &cancelled) || view.dialog.is_none() {
                    return;
                }
                view.change(|dialog| dialog.busy = false);
                match outcome {
                    Ok(value) => apply(view, value, cx),
                    Err(error) => {
                        view.report(summary, &error, cx);
                        if !view.dialog().is_some_and(SecretSaveDialog::can_retry) {
                            view.close(false, cx);
                        }
                    }
                }
            },
        );
    }

    fn report(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        if is_user_cancelled(error) {
            return;
        }
        self.messages.update(cx, |messages, cx| match error {
            Error::PasswordManager { reason } => {
                let reason = copy::password_manager_failure(*reason).to_owned();
                messages.push_severity(MessageSeverity::Error, summary, Some(reason), None, cx);
            }
            error => messages.push_error(summary, error, cx),
        });
    }

    fn change(&mut self, change: impl FnOnce(&mut SecretSaveDialog)) {
        if let Some(dialog) = &mut self.dialog {
            change(dialog);
        }
    }

    fn choose_account(&mut self, index: usize, cx: &mut Context<Self>) {
        self.change(|dialog| {
            dialog.account = Some(index);
            dialog.vaults.clear();
            dialog.vault = None;
        });
        let account = self.dialog().and_then(SecretSaveDialog::chosen_account);
        let Some(account) = account.map(|account| account.id.clone()) else {
            return;
        };
        self.run(
            (copy::JOB_SECRET_SAVE_LOADING, copy::SECRET_SAVE_UNREAD),
            move |manager, store, cancelled| vault_choice(manager, store, &account, cancelled),
            cx,
            |view, choice, cx| {
                if choice.vaults.is_empty() {
                    let reason = PasswordManagerError::UnknownVault;
                    view.report(copy::SECRET_SAVE_UNREAD, &Error::PasswordManager { reason }, cx);
                }
                view.change(|dialog| {
                    let only = (choice.vaults.len() == 1).then_some(0);
                    dialog.vault = choice.last.or(only);
                    dialog.vaults = choice.vaults;
                });
            },
        );
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some((target, item)) =
            self.dialog().and_then(|dialog| Some((dialog.target()?, dialog.item.clone())))
        else {
            return;
        };
        self.run(
            (copy::JOB_SECRET_SAVE, copy::SECRET_SAVE_FAILED),
            move |manager, store, cancelled| save_secret(manager, store, &item, &target, cancelled),
            cx,
            |view, saved, cx| {
                if let Some(error) = saved.not_remembered {
                    view.report(copy::SECRET_SAVE_NOT_REMEMBERED, &error, cx);
                }
                view.close(true, cx);
            },
        );
    }

    fn close(&mut self, saved: bool, cx: &mut Context<Self>) {
        self.cancelled.store(true, Ordering::Release);
        self.dialog = None;
        cx.emit(SecretSaveClosed { saved });
    }

    pub fn act(&mut self, action: SecretSaveAction, cx: &mut Context<Self>) {
        let busy = self.dialog().is_none_or(|dialog| dialog.busy);
        match action {
            SecretSaveAction::Close => self.close(false, cx),
            _ if busy => {}
            SecretSaveAction::EditTitle(title) => self.change(|dialog| dialog.item.title = title),
            SecretSaveAction::Toggle(menu) => self.change(|dialog| dialog.menu = menu),
            SecretSaveAction::ChooseAccount(index) => self.choose_account(index, cx),
            SecretSaveAction::ChooseVault(index) => self.change(|dialog| {
                dialog.vault = Some(index);
                dialog.menu = None;
            }),
            SecretSaveAction::Submit => self.submit(cx),
        }
        cx.notify();
    }
}

impl Drop for SecretSaveView {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Render for SecretSaveView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = &self.dialog else {
            return div().into_any_element();
        };
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        let view = cx.entity();
        let on_action: ActionHandler<SecretSaveAction> =
            Rc::new(move |action, cx: &mut App| view.update(cx, |view, cx| view.act(action, cx)));
        secret_save_dialog(dialog, &self.focus, &on_action)
    }
}
