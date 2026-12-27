use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AsyncApp, ClickEvent, ClipboardItem, Context, Div, IntoElement, ParentElement,
    Styled, WeakEntity, Window, div,
};
use shared_errors::Error;
use shared_types::TrackerConnection;
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollment,
};
use shared_types::provider::{ProviderKind, ProviderSignInState, ProviderSignInStatus};

use super::{ForgeWizardRequested, ProviderAccountsChanged, SettingsView, report_to};
use crate::atoms::{ActionHandler, secondary_button};
use crate::copy;
use crate::element_ids::SETTINGS_WIZARD_ID;
use crate::jobs::{JobOutcome, tracked_view};
use crate::messages::MessageKind;
use crate::messages::failure_detail;
use crate::model::{
    AccountAction, AccountForm, AccountTab, ConsequenceView, IntegrationKind, ManagedCommand,
    ManagedPage, ManagedRow, ManagedState, ManagementConfirmation, SIGN_IN_KINDS,
    SignInAvailability, has_trackers, sign_in_failure_detail, sign_in_finished,
};
use crate::molecules::settings_groups;
use crate::organisms::{
    GitVaneSignInModal, account_connect, account_dialog, confirmation_card, gitvane_account_row,
    gitvane_sign_in_modal, tracker_connect, tracker_empty_line,
};
use crate::runtime::RuntimeFuture;
use crate::views::SpacesView;
use crate::views::open_external;

const SIGN_IN_POLL_INTERVAL: Duration = Duration::from_secs(2);

tracked_view!(SettingsView);

#[derive(Clone, Copy)]
enum DeviceStage {
    Begin,
    Poll,
}

type DeviceAccept<S> = fn(
    &mut SettingsView,
    u64,
    Result<S, Error>,
    DeviceStage,
    &mut Context<SettingsView>,
) -> Option<Duration>;

struct SignInProgress {
    job: u64,
    status: ProviderSignInStatus,
}

#[derive(Default)]
struct GitVaneProgress {
    status: Option<GitVaneAccountStatus>,
    job: Option<u64>,
    calling: bool,
}

fn idle_when_failed(mut status: GitVaneAccountStatus) -> GitVaneAccountStatus {
    if matches!(
        status.state,
        GitVaneConnectionState::Denied
            | GitVaneConnectionState::Expired
            | GitVaneConnectionState::Cancelled
    ) {
        status.state = GitVaneConnectionState::Disconnected;
    }
    status
}

#[derive(Default)]
pub(super) struct AccountsState {
    gitvane: GitVaneProgress,
    pub(super) form: AccountForm,
    sign_in: Option<SignInProgress>,
    beginning: bool,
    removing_tracker: Option<TrackerConnection>,
    pub(super) remaining: Option<TrackerConnection>,
}

impl AccountsState {
    pub(super) fn close_menu(&mut self) -> bool {
        let was_open = self.form.menu().is_some();
        self.form.set_menu(None);
        was_open
    }

    pub(super) fn clear_tracker_removal(&mut self) {
        self.removing_tracker = None;
    }

    pub(super) fn begin_tracker_removal(&mut self, tracker: TrackerConnection) {
        self.removing_tracker = Some(tracker);
    }

    pub(super) fn prefill_tracker_email(
        &mut self,
        connection_id: &str,
        loaded: Result<Option<String>, Error>,
    ) -> Result<(), Error> {
        self.form.prefill_email(connection_id, loaded)
    }

    pub(super) fn begin_tracker_edit(&mut self, tracker: &TrackerConnection) {
        self.form.begin_edit(tracker, None);
    }
}

impl SettingsView {
    fn account_handler(cx: &mut Context<Self>) -> ActionHandler<AccountAction> {
        let entity = cx.entity();
        Rc::new(move |action, cx| entity.update(cx, |view, cx| view.account_action(action, cx)))
    }

    pub(super) fn account_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.accounts.form.is_open()
            && self.managed_page() == Some(ManagedPage::GitAccounts)
            && !SpacesView::is_open(self.spaces.as_ref(), cx);
        self.account_focus.follow_inside(open, window, cx);
        let signing = open && (self.accounts.beginning || self.accounts.sign_in.is_some());
        if std::mem::replace(&mut self.account_signing, signing) != signing && open {
            window.focus(&self.account_focus.trap, cx);
        }
        open.then(|| {
            let status = self.accounts.sign_in.as_ref().map(|progress| &progress.status);
            let choices = SIGN_IN_KINDS
                .map(|kind| (kind, SignInAvailability::of(kind, self.accounts.beginning)));
            account_dialog(
                &self.accounts.form,
                Some((status, choices, &self.account_scroll)),
                false,
                &self.account_focus.trap,
                &Self::account_handler(cx),
            )
        })
    }

    pub(super) fn gitvane_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.gitvane_enrollment().is_some()
            && self.managed_page() == Some(ManagedPage::GitAccounts)
            && !SpacesView::is_open(self.spaces.as_ref(), cx);
        self.gitvane_focus.follow_inside(open, window, cx);
        open.then(|| self.gitvane_enrollment()).flatten().map(|enrollment| {
            gitvane_sign_in_modal(
                &GitVaneSignInModal {
                    enrollment,
                    calling: self.accounts.gitvane.calling,
                    focus: &self.gitvane_focus.trap,
                },
                &Self::account_handler(cx),
            )
        })
    }

    pub(super) fn tracker_removal_question(&self, cx: &mut Context<Self>) -> Option<Div> {
        let tracker = self.accounts.removing_tracker.as_ref()?;
        let (confirm_entity, cancel_entity) = (cx.entity(), cx.entity());
        Some(confirmation_card(
            &ManagementConfirmation::remove_tracker(tracker.label.clone()),
            &ConsequenceView::none(),
            Box::new(move |_, _, cx| {
                confirm_entity.update(cx, |view, cx| view.confirm_tracker_removal(cx))
            }),
            Box::new(move |_, _, cx| cancel_entity.update(cx, |view, cx| view.cancel_question(cx))),
        ))
    }

    pub(super) fn accounts_section(&self, cx: &mut Context<Self>) -> Div {
        let on_action = Self::account_handler(cx);
        let empty_line = matches!(
            self.managed_state(),
            Some(ManagedState::Loaded(rows)) if !has_trackers(rows)
        )
        .then(|| tracker_empty_line().into_any_element());
        let (tracker_rows, account_rows): (Vec<ManagedRow>, Vec<ManagedRow>) = match self
            .managed_state()
        {
            Some(ManagedState::Loaded(rows)) => rows.iter().cloned().partition(|row| row.tracker),
            _ => (Vec::new(), Vec::new()),
        };
        let rows = |rows: &[ManagedRow], cx: &mut Context<Self>| {
            Self::managed_rows(rows, &[], &self.models.busy, self.models.menu(), cx)
        };
        let tracker_list = rows(&tracker_rows, cx);
        let connected = rows(&account_rows, cx);
        let trackers = tracker_connect(
            tracker_list.into_iter().chain(empty_line),
            self.accounts.remaining.is_some(),
            (&self.account_focus.openers, cx),
            &on_action,
        );
        let progress = &self.accounts.gitvane;
        let gitvane = progress.status.as_ref().map(|status| {
            gitvane_account_row(status, progress.job.is_some() || progress.calling, &on_action)
        });
        let accounts = account_connect(
            gitvane.into_iter().chain(connected),
            (&self.account_focus.openers, cx),
            &on_action,
        );
        settings_groups([accounts.into_any_element(), trackers.into_any_element()]).child(
            div().flex().child(secondary_button(
                SETTINGS_WIZARD_ID,
                copy::WIZARD_REOPEN,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ForgeWizardRequested)),
            )),
        )
    }

    fn confirm_tracker_removal(&mut self, cx: &mut Context<Self>) {
        if let Some(tracker) = self.accounts.removing_tracker.take() {
            self.run_managed(ManagedCommand::RemoveTracker(tracker), cx);
        }
        cx.notify();
    }

    pub fn sign_in_to_github(&mut self, cx: &mut Context<Self>) {
        self.accounts.form.select_kind(IntegrationKind::GitHub);
        self.accounts.form.pick_tab(AccountTab::default());
        self.account_action(AccountAction::SignIn(ProviderKind::GitHub), cx);
    }

    pub fn account_action(&mut self, action: AccountAction, cx: &mut Context<Self>) {
        match action {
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
            AccountAction::ConnectGitVane => self.begin_gitvane(cx),
            AccountAction::CancelGitVane => self.cancel_gitvane(cx),
            AccountAction::DisconnectGitVane => self.disconnect_gitvane(cx),
            AccountAction::OpenGitVaneVerification => open_external(
                Ok(self.gitvane_enrollment().map(|enrollment| enrollment.verification_url.clone())),
                copy::ACCOUNT_SIGN_IN_OPEN_FAILED,
                &self.messages,
                Some(copy::ACCOUNT_GITVANE_GROUP),
                cx,
            ),
            AccountAction::CopyGitVaneCode => {
                if let Some(enrollment) = self.gitvane_enrollment() {
                    cx.write_to_clipboard(ClipboardItem::new_string(enrollment.user_code.clone()));
                }
            }
            AccountAction::SetMenu(menu) => self.accounts.form.set_menu(menu),
            AccountAction::PickTab(tab) => self.accounts.form.pick_tab(tab),
            AccountAction::PickKind(kind) => self.accounts.form.select_kind(kind),
            AccountAction::PickDeployment(deployment) => {
                self.accounts.form.pick_deployment(deployment)
            }
            AccountAction::PickTokenKind(kind) => self.accounts.form.pick_token_kind(kind),
            AccountAction::PickScope(scope) => self.accounts.form.pick_scope(scope),
            AccountAction::Close => self.accounts.form.close(),
            AccountAction::RemoveRemaining => {
                if let Some(tracker) = self.accounts.remaining.clone() {
                    self.run_managed(ManagedCommand::RemoveLeftoverCredentials(tracker), cx);
                }
            }
            AccountAction::BindPrefixes | AccountAction::ClearPrefixes => {}
            AccountAction::Edit(field, text) => self.accounts.form.set_text(field, text),
            AccountAction::Submit => self.submit_account(cx),
        }
        cx.notify();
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
                failure_detail(&error),
                cx,
            );
        }
    }

    fn signing(&self, job: u64) -> bool {
        self.accounts.sign_in.as_ref().is_some_and(|progress| progress.job == job)
    }

    fn drive_device_flow<S: 'static>(
        &self,
        job: u64,
        begin: RuntimeFuture<S>,
        poll: impl Fn(&Self) -> Option<RuntimeFuture<S>> + 'static,
        accept: DeviceAccept<S>,
        active: fn(&Self, u64) -> bool,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let began = begin.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let mut next =
                view.update(cx, |view, cx| accept(view, job, began, DeviceStage::Begin, cx));
            while let Some(interval) = next {
                cx.background_executor().timer(interval).await;
                let Some(polling) = view.read_with(cx, |view, _| poll(view)) else {
                    return;
                };
                let polled = polling.await;
                next = view.update(cx, |view, cx| {
                    active(view, job)
                        .then(|| accept(view, job, polled, DeviceStage::Poll, cx))
                        .flatten()
                });
            }
        })
        .detach();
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
        self.drive_device_flow(
            job,
            backend.sign_in_begin(kind, self.accounts.form.scope()),
            move |view| {
                let progress = view.accounts.sign_in.as_ref()?;
                Some(backend.sign_in_poll(progress.status.attempt_id.clone()))
            },
            Self::accept_sign_in,
            Self::signing,
            cx,
        );
        cx.notify();
    }

    fn accept_sign_in(
        &mut self,
        job: u64,
        result: Result<ProviderSignInStatus, Error>,
        stage: DeviceStage,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        let summary = match stage {
            DeviceStage::Begin => {
                self.accounts.beginning = false;
                copy::ACCOUNT_SIGN_IN_FAILED
            }
            DeviceStage::Poll => copy::ACCOUNT_SIGN_IN_POLL_FAILED,
        };
        let status = match result {
            Ok(status) => status,
            Err(error) => {
                self.fail_sign_in(job, summary, error, cx);
                return None;
            }
        };
        let finished = sign_in_finished(status.state);
        self.accounts.sign_in = Some(SignInProgress { job, status });
        if finished {
            self.settle_sign_in(job, cx);
            return None;
        }
        cx.notify();
        Some(SIGN_IN_POLL_INTERVAL)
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
        let detail = failure_detail(&error);
        self.report_account(copy::ACCOUNT_SIGN_IN_GROUP, None, summary, detail, cx);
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
            ProviderSignInState::Connected => {
                if !self.accounts.form.integration().is_tracker() {
                    self.accounts.form.close();
                }
                self.account_connected(cx);
            }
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
        self.spawn_tracked(
            copy::JOB_CANCELLING_SIGN_IN,
            backend.sign_in_cancel(progress.status.attempt_id.clone()),
            cx,
            move |view, outcome, cx| match outcome {
                Ok(status) if view.signing(job) => {
                    view.accept_sign_in(job, Ok(status), DeviceStage::Poll, cx);
                }
                Ok(_) => {}
                Err(error) => view.report_account(
                    copy::ACCOUNT_SIGN_IN_GROUP,
                    None,
                    copy::ACCOUNT_SIGN_IN_CANCEL_FAILED,
                    failure_detail(&error),
                    cx,
                ),
            },
        );
    }

    fn open_verification(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(progress) = &self.accounts.sign_in else {
            return;
        };
        let opening = backend.sign_in_open(progress.status.attempt_id.clone());
        self.spawn_tracked(None, opening, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report_account(
                    copy::ACCOUNT_SIGN_IN_GROUP,
                    None,
                    copy::ACCOUNT_SIGN_IN_OPEN_FAILED,
                    failure_detail(&error),
                    cx,
                );
            }
        });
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
        let (connecting, failure) = backend.connect_account(request);
        self.spawn_tracked(
            copy::JOB_CONNECTING_ACCOUNT,
            connecting,
            cx,
            move |view, outcome, cx| {
                view.accounts.form.clear_token();
                match outcome {
                    Ok(follow_ups) => {
                        view.accounts.form.close();
                        view.account_connected(cx);
                        view.accounts.remaining = follow_ups.partial;
                        for (summary, error) in follow_ups.reports {
                            view.report_account(
                                copy::ACCOUNT_CONNECT_GROUP,
                                None,
                                summary,
                                failure_detail(&error),
                                cx,
                            );
                        }
                    }
                    Err(error) => view.report_account(
                        copy::ACCOUNT_CONNECT_GROUP,
                        None,
                        failure,
                        failure_detail(&error),
                        cx,
                    ),
                }
            },
        );
    }

    fn gitvane_enrollment(&self) -> Option<&GitVaneEnrollment> {
        self.accounts.gitvane.status.as_ref()?.enrollment.as_ref()
    }

    fn gitvane_active(&self, job: u64) -> bool {
        self.accounts.gitvane.job == Some(job)
    }

    pub(super) fn refresh_gitvane(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.spawn_tracked(
            copy::JOB_LOADING_GITVANE,
            backend.gitvane_status(),
            cx,
            |view, outcome, cx| match outcome {
                Ok(status) if view.accounts.gitvane.job.is_none() => {
                    view.accounts.gitvane.status = Some(idle_when_failed(status))
                }
                Ok(_) => {}
                Err(error) => view.report_account(
                    copy::ACCOUNT_GITVANE_GROUP,
                    None,
                    copy::ACCOUNT_GITVANE_STATUS_FAILED,
                    failure_detail(&error),
                    cx,
                ),
            },
        );
    }

    fn begin_gitvane(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.accounts.gitvane.job.is_some() {
            return;
        }
        let job = self.jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_CONNECTING_GITVANE, cx));
        self.accounts.gitvane.job = Some(job);
        self.drive_device_flow(
            job,
            backend.gitvane_begin(),
            move |_| Some(backend.gitvane_status()),
            |view, job, polled, _, cx| view.accept_gitvane(job, polled, cx),
            Self::gitvane_active,
            cx,
        );
        cx.notify();
    }

    fn accept_gitvane(
        &mut self,
        job: u64,
        polled: Result<GitVaneAccountStatus, Error>,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        let status = match polled {
            Ok(status) => status,
            Err(error) => {
                self.accounts.gitvane.status = None;
                self.settle_gitvane(job, JobOutcome::Failed, cx);
                self.refresh_gitvane(cx);
                self.report_account(
                    copy::ACCOUNT_GITVANE_GROUP,
                    None,
                    copy::ACCOUNT_GITVANE_FAILED,
                    failure_detail(&error),
                    cx,
                );
                return None;
            }
        };
        let state = status.state;
        let next = status
            .enrollment
            .as_ref()
            .map(|enrollment| Duration::from_secs(u64::from(enrollment.poll_interval_seconds)));
        self.accounts.gitvane.status = Some(idle_when_failed(status));
        cx.notify();
        if state == GitVaneConnectionState::Pending {
            return next;
        }
        let outcome = match state {
            GitVaneConnectionState::Connected => JobOutcome::Finished,
            GitVaneConnectionState::Cancelled => JobOutcome::Cancelled,
            _ => JobOutcome::Failed,
        };
        self.settle_gitvane(job, outcome, cx);
        if state == GitVaneConnectionState::Connected {
            cx.emit(ProviderAccountsChanged);
        }
        if outcome != JobOutcome::Failed {
            self.messages
                .update(cx, |messages, cx| messages.dismiss_group(copy::ACCOUNT_GITVANE_GROUP, cx));
        } else {
            self.report_account(
                copy::ACCOUNT_GITVANE_GROUP,
                None,
                copy::ACCOUNT_GITVANE_FAILED,
                copy::gitvane_failure(state).to_owned(),
                cx,
            );
        }
        None
    }

    fn settle_gitvane(&mut self, job: u64, outcome: JobOutcome, cx: &mut Context<Self>) {
        self.accounts.gitvane.job = None;
        self.finish_job(job, outcome, cx);
        cx.notify();
    }

    fn cancel_gitvane(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let (Some(job), Some(enrollment)) = (self.accounts.gitvane.job, self.gitvane_enrollment())
        else {
            return;
        };
        if self.accounts.gitvane.calling {
            return;
        }
        let cancelling = backend.gitvane_cancel(enrollment.attempt_id.clone());
        self.accounts.gitvane.calling = true;
        self.spawn_tracked(
            copy::JOB_CANCELLING_SIGN_IN,
            cancelling,
            cx,
            move |view, outcome, cx| {
                view.accounts.gitvane.calling = false;
                match outcome {
                    Ok(status) if view.gitvane_active(job) => {
                        view.accept_gitvane(job, Ok(status), cx);
                    }
                    Ok(_) => {}
                    Err(error) => view.report_account(
                        copy::ACCOUNT_GITVANE_GROUP,
                        None,
                        copy::ACCOUNT_SIGN_IN_CANCEL_FAILED,
                        failure_detail(&error),
                        cx,
                    ),
                }
            },
        );
    }

    fn disconnect_gitvane(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.accounts.gitvane.job.is_some() || self.accounts.gitvane.calling {
            return;
        }
        self.accounts.gitvane.calling = true;
        self.spawn_tracked(
            copy::JOB_DISCONNECTING_GITVANE,
            backend.gitvane_disconnect(),
            cx,
            |view, outcome, cx| {
                view.accounts.gitvane.calling = false;
                match outcome {
                    Ok(()) => {
                        view.refresh_gitvane(cx);
                        cx.emit(ProviderAccountsChanged);
                    }
                    Err(error) => view.report_account(
                        copy::ACCOUNT_GITVANE_GROUP,
                        None,
                        copy::ACCOUNT_GITVANE_DISCONNECT_FAILED,
                        failure_detail(&error),
                        cx,
                    ),
                }
            },
        );
    }
}
