use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AsyncApp, ClipboardItem, Context, Div, IntoElement, KeyDownEvent, ParentElement, Styled,
    WeakEntity, div,
};
use shared_errors::Error;
use shared_types::TrackerConnection;
use shared_types::provider::{ProviderKind, ProviderSignInState, ProviderSignInStatus};

use super::{ProviderAccountsChanged, SettingsView, report_to};
use crate::atoms::{ActionHandler, action_click, edited_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{ACCOUNT_REMOVE_REMAINING_ID, KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::jobs::{JobOutcome, track};
use crate::messages::MessageKind;
use crate::model::{
    AccountAction, AccountForm, ConsequenceView, ManagedCommand, ManagedPage, ManagedRow,
    ManagedState, ManagementConfirmation, SIGN_IN_KINDS, SignInAvailability, has_trackers,
    sign_in_failure_detail, sign_in_finished,
};
use crate::organisms::{account_connect, confirmation_card, tracker_connect, tracker_empty_line};

const SIGN_IN_POLL_INTERVAL: Duration = Duration::from_secs(2);

struct SignInProgress {
    job: u64,
    status: ProviderSignInStatus,
}

#[derive(Default)]
pub(super) struct AccountsState {
    form: AccountForm,
    sign_in: Option<SignInProgress>,
    beginning: bool,
    removing_tracker: Option<TrackerConnection>,
    remaining: Option<TrackerConnection>,
}

impl AccountsState {
    pub(super) fn close_menu(&mut self) -> bool {
        let was_open = self.form.menu().is_some();
        self.form.set_menu(None);
        was_open
    }

    pub(super) fn unfocus(&mut self) {
        self.form.focus(None);
    }

    pub(super) fn clear_tracker_removal(&mut self) {
        self.removing_tracker = None;
    }

    pub(super) fn begin_tracker_removal(&mut self, tracker: TrackerConnection) {
        self.removing_tracker = Some(tracker);
    }

    pub(super) fn begin_tracker_edit(&mut self, tracker: &TrackerConnection) {
        self.form.begin_edit(tracker, None);
    }
}

impl SettingsView {
    pub(super) fn accounts_section(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_action: ActionHandler<AccountAction> = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.account_action(action, cx))
        });
        let no_accounts =
            matches!(self.managed_state(), Some(ManagedState::Loaded(rows)) if rows.is_empty());
        let confirmation = self.accounts.removing_tracker.as_ref().map(|tracker| {
            let (confirm_entity, cancel_entity) = (cx.entity(), cx.entity());
            confirmation_card(
                &ManagementConfirmation::remove_tracker(tracker.label.clone()),
                &ConsequenceView::none(),
                Box::new(move |_, _, cx| {
                    confirm_entity.update(cx, |view, cx| view.confirm_tracker_removal(cx))
                }),
                Box::new(move |_, _, cx| {
                    cancel_entity.update(cx, |view, cx| view.cancel_tracker_removal(cx))
                }),
            )
        });
        let empty_line = matches!(
            self.managed_state(),
            Some(ManagedState::Loaded(rows)) if !has_trackers(rows)
        )
        .then(|| tracker_empty_line().into_any_element());
        let remaining = self.accounts.remaining.is_some().then(|| {
            text_action(
                ACCOUNT_REMOVE_REMAINING_ID,
                copy::ACCOUNT_REMOVE_REMAINING,
                true,
                action_click(&on_action, AccountAction::RemoveRemaining),
            )
            .into_any_element()
        });
        let (tracker_rows, account_rows): (Vec<ManagedRow>, Vec<ManagedRow>) = match self
            .managed_state()
        {
            Some(ManagedState::Loaded(rows)) => rows.iter().cloned().partition(|row| row.tracker),
            _ => (Vec::new(), Vec::new()),
        };
        let list = |rows: &[ManagedRow], cx: &mut Context<Self>| {
            (!rows.is_empty()).then(|| {
                Self::managed_list(rows, &[], &self.models.busy, self.models.menu(), cx)
                    .into_any_element()
            })
        };
        let tracker_list = list(&tracker_rows, cx);
        let connected = list(&account_rows, cx).map(|accounts| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(section_title(copy::ACCOUNT_CONNECTED_TITLE))
                .child(accounts)
        });
        let trackers = tracker_connect(
            &self.accounts.form,
            tracker_list.into_iter().chain(empty_line).chain(remaining),
            &on_action,
        );
        account_connect(
            &self.accounts.form,
            self.accounts.form.visible(no_accounts),
            Some((
                self.accounts.sign_in.as_ref().map(|progress| &progress.status),
                SIGN_IN_KINDS
                    .map(|kind| (kind, SignInAvailability::of(kind, self.accounts.beginning))),
            )),
            connected,
            &on_action,
        )
        .child(trackers)
        .children(confirmation)
    }

    fn confirm_tracker_removal(&mut self, cx: &mut Context<Self>) {
        if let Some(tracker) = self.accounts.removing_tracker.take() {
            self.run_managed(ManagedCommand::RemoveTracker(tracker), cx);
        }
        cx.notify();
    }

    fn cancel_tracker_removal(&mut self, cx: &mut Context<Self>) {
        self.accounts.clear_tracker_removal();
        cx.notify();
    }

    pub fn account_action(&mut self, action: AccountAction, cx: &mut Context<Self>) {
        match action {
            AccountAction::Toggle => {
                let no_accounts = matches!(
                    self.managed_state(),
                    Some(ManagedState::Loaded(rows)) if rows.is_empty()
                );
                let visible = self.accounts.form.visible(no_accounts);
                self.accounts.form.toggle(visible);
            }
            AccountAction::SignIn(kind) => self.begin_sign_in(kind, cx),
            AccountAction::CancelSignIn => self.cancel_sign_in(cx),
            AccountAction::OpenVerification => self.open_verification(cx),
            AccountAction::CopyCode => {
                if let Some(progress) = &self.accounts.sign_in
                    && let Some(code) = &progress.status.user_code
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                }
            }
            AccountAction::CycleScope => self.accounts.form.cycle_scope(),
            AccountAction::SetMenu(menu) => self.accounts.form.set_menu(menu),
            AccountAction::PickKind(kind) => self.accounts.form.select_kind(kind),
            AccountAction::PickDeployment(deployment) => {
                self.accounts.form.pick_deployment(deployment)
            }
            AccountAction::PickTokenKind(kind) => self.accounts.form.pick_token_kind(kind),
            AccountAction::CancelEdit => self.accounts.form.close(),
            AccountAction::RemoveRemaining => {
                if let Some(tracker) = self.accounts.remaining.take() {
                    self.run_managed(ManagedCommand::RemoveTracker(tracker), cx);
                }
            }
            AccountAction::ConnectTracker => self.accounts.form.connect_tracker(),
            AccountAction::BindPrefixes | AccountAction::ClearPrefixes => {
                let error =
                    Error::Validation { reason: copy::ACCOUNT_PREFIXES_UNAVAILABLE.to_owned() };
                self.report_account(
                    copy::ACCOUNT_FORM_GROUP,
                    None,
                    copy::ACCOUNT_FORM_INCOMPLETE,
                    error.to_string(),
                    cx,
                );
            }
            AccountAction::Focus(field) => self.accounts.form.focus(Some(field)),
            AccountAction::Submit => self.submit_account(cx),
        }
        cx.notify();
    }

    pub(super) fn account_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.accounts.form.focused() else {
            return false;
        };
        match event.keystroke.key.as_str() {
            KEY_ENTER if !field.multiline() => self.submit_account(cx),
            KEY_TAB => self.accounts.form.focus_next(),
            KEY_ESCAPE => self.accounts.form.focus(None),
            _ => {
                let text = self.accounts.form.text(field);
                if let Some(edited) = edited_text(text, &event.keystroke, field.multiline()) {
                    self.accounts.form.set_text(field, edited);
                }
            }
        }
        cx.notify();
        true
    }

    fn report_account(
        &self,
        group: &'static str,
        code: Option<String>,
        summary: &'static str,
        detail: String,
        cx: &mut Context<Self>,
    ) {
        report_to(&self.messages, group, MessageKind::SettingsFailed, code, summary, detail, cx);
    }

    fn finish_job(&self, job: u64, outcome: JobOutcome, cx: &mut Context<Self>) {
        if let Err(error) = self.jobs.update(cx, |jobs, cx| jobs.finish(job, outcome, cx)) {
            self.report_account(
                copy::ACCOUNT_SIGN_IN_GROUP,
                None,
                copy::JOB_UNTRACKED,
                error.to_string(),
                cx,
            );
        }
    }

    fn signing(&self, job: u64) -> bool {
        self.accounts.sign_in.as_ref().is_some_and(|progress| progress.job == job)
    }

    fn begin_sign_in(&mut self, kind: ProviderKind, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.accounts.sign_in.is_some() || self.accounts.beginning {
            return;
        }
        self.accounts.beginning = true;
        let job = self.jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_SIGNING_IN, cx));
        let beginning = backend.sign_in_begin(kind, self.accounts.form.scope());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let began = beginning.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let mut next = view.update(cx, |view, cx| {
                view.accounts.beginning = false;
                match began {
                    Ok(status) => {
                        view.accounts.sign_in = Some(SignInProgress { job, status });
                        view.advance_sign_in(job, cx)
                    }
                    Err(error) => {
                        view.fail_sign_in(job, copy::ACCOUNT_SIGN_IN_FAILED, error, cx);
                        None
                    }
                }
            });
            while let Some(attempt) = next {
                cx.background_executor().timer(SIGN_IN_POLL_INTERVAL).await;
                let polled = backend.sign_in_poll(attempt).await;
                next = view.update(cx, |view, cx| {
                    if !view.signing(job) {
                        return None;
                    }
                    match polled {
                        Ok(status) => view.accept_status(job, status, cx),
                        Err(error) => {
                            view.fail_sign_in(job, copy::ACCOUNT_SIGN_IN_POLL_FAILED, error, cx);
                            None
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn accept_status(
        &mut self,
        job: u64,
        status: ProviderSignInStatus,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.accounts.sign_in.as_mut().filter(|progress| progress.job == job)?.status = status;
        self.advance_sign_in(job, cx)
    }

    fn advance_sign_in(&mut self, job: u64, cx: &mut Context<Self>) -> Option<String> {
        let status = &self.accounts.sign_in.as_ref()?.status;
        if !sign_in_finished(status.state) {
            cx.notify();
            return Some(status.attempt_id.clone());
        }
        self.settle_sign_in(job, cx);
        None
    }

    fn fail_sign_in(
        &mut self,
        job: u64,
        summary: &'static str,
        error: Error,
        cx: &mut Context<Self>,
    ) {
        self.accounts.sign_in = None;
        self.finish_job(job, JobOutcome::Failed, cx);
        self.report_account(copy::ACCOUNT_SIGN_IN_GROUP, None, summary, error.to_string(), cx);
        cx.notify();
    }

    fn settle_sign_in(&mut self, job: u64, cx: &mut Context<Self>) {
        let Some(progress) = self.accounts.sign_in.take() else {
            return;
        };
        let state = progress.status.state;
        let outcome = match state {
            ProviderSignInState::Connected => JobOutcome::Finished,
            ProviderSignInState::Cancelled => JobOutcome::Cancelled,
            _ => JobOutcome::Failed,
        };
        self.finish_job(job, outcome, cx);
        match state {
            ProviderSignInState::Connected => self.account_connected(cx),
            ProviderSignInState::Cancelled => {}
            _ => self.report_account(
                copy::ACCOUNT_SIGN_IN_GROUP,
                None,
                copy::sign_in_failure(state),
                sign_in_failure_detail(&progress.status),
                cx,
            ),
        }
        cx.notify();
    }

    fn account_connected(&mut self, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(copy::ACCOUNT_SIGN_IN_GROUP, cx);
            messages.dismiss_group(copy::ACCOUNT_CONNECT_GROUP, cx);
            messages.dismiss_group(copy::ACCOUNT_FORM_GROUP, cx);
        });
        self.accounts.form.close();
        cx.emit(ProviderAccountsChanged);
        if self.managed_page() == Some(ManagedPage::GitAccounts) {
            self.load_managed(ManagedPage::GitAccounts, cx);
        }
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(progress) = &self.accounts.sign_in else {
            return;
        };
        let job = progress.job;
        let cancelling = backend.sign_in_cancel(progress.status.attempt_id.clone());
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_CANCELLING_SIGN_IN, cancelling, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(status) => {
                    view.accept_status(job, status, cx);
                }
                Err(error) => view.report_account(
                    copy::ACCOUNT_SIGN_IN_GROUP,
                    None,
                    copy::ACCOUNT_SIGN_IN_CANCEL_FAILED,
                    error.to_string(),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn open_verification(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(progress) = &self.accounts.sign_in else {
            return;
        };
        let opening = backend.sign_in_open(progress.status.attempt_id.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = opening.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if let Err(error) = outcome {
                    view.report_account(
                        copy::ACCOUNT_SIGN_IN_GROUP,
                        None,
                        copy::ACCOUNT_SIGN_IN_OPEN_FAILED,
                        error.to_string(),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn submit_account(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = match self.accounts.form.request() {
            Ok(request) => request,
            Err(field) => {
                self.report_account(
                    copy::ACCOUNT_FORM_GROUP,
                    Some(field.label().to_owned()),
                    copy::ACCOUNT_FORM_INCOMPLETE,
                    copy::account_field_required(field.label()),
                    cx,
                );
                return;
            }
        };
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let (connecting, failure) = backend.connect_account(request);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_CONNECTING_ACCOUNT, connecting, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.accounts.form.clear_token();
                match outcome {
                    Ok(follow_ups) => {
                        view.account_connected(cx);
                        view.accounts.remaining = follow_ups.partial;
                        for (summary, error) in follow_ups.reports {
                            view.report_account(
                                copy::ACCOUNT_CONNECT_GROUP,
                                None,
                                summary,
                                error.to_string(),
                                cx,
                            );
                        }
                    }
                    Err(error) => view.report_account(
                        copy::ACCOUNT_CONNECT_GROUP,
                        None,
                        failure,
                        error.to_string(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
