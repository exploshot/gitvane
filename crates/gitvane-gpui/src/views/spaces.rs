use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::space_service::{JoinOffer, RecoveryOffer, SpaceService};
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, KeyDownEvent,
    MouseDownEvent, Render, WeakEntity, Window, deferred, div,
};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use team_docs::{AdmissionCode, RecordId, RecoveryKey, Seat, SpaceId, Zeroizing};
use tokio::sync::broadcast::error::RecvError;
use workspace_runtime::live_spaces::{SpaceEvent, SpaceNotice, SpaceReport};
use workspace_runtime::space_admin::{AdminOutcome, Notices, Recovered};

use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::{BackgroundJobs, JobOutcome, tracked_view};
use crate::messages::{MessageCentre, MessageSeverity, ToastAction};
use crate::model::{
    ManagedPage, SpaceAction, SpaceDialog, SpaceSecret, SpaceState, SpaceStep, SpacesModel,
};
use crate::molecules::{FocusTrap, dismissable_overlay};
use crate::organisms::{space_dialog, space_link_group, space_page};
use crate::space_backend::SpaceBackend;
use crate::theme;

pub struct SpaceSettingsRequested(pub ManagedPage);

impl EventEmitter<SpaceSettingsRequested> for SpacesView {}

#[derive(Default)]
enum Held {
    #[default]
    Nothing,
    Join(JoinOffer),
    Recovery(RecoveryOffer),
    Replacement(Recovered),
}

pub struct SpacesView {
    backend: SpaceBackend,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    model: SpacesModel,
    held: Held,
    focus: FocusHandle,
    focus_pending: bool,
    warned: HashMap<SpaceId, Vec<String>>,
    announced: HashMap<SpaceId, RecordId>,
    recovery_asked: HashSet<SpaceId>,
}

tracked_view!(SpacesView);

fn relay_space_reason(error: &Error) -> Option<RelaySpaceError> {
    match error {
        Error::RelaySpace { reason } => Some(*reason),
        _ => None,
    }
}

async fn new_recovery_code(service: &SpaceService, space: SpaceId) -> Result<SpaceSecret> {
    Ok(service.recovery_key(space).await?.to_code())
}

impl SpacesView {
    pub fn new(
        backend: SpaceBackend,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut notices = backend.live().subscribe();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let notice = match notices.recv().await {
                    Ok(notice) => Some(notice),
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => return,
                };
                let Some(view) = this.upgrade() else {
                    return;
                };
                view.update(cx, |view, cx| match notice {
                    Some(notice) => view.noticed(notice, cx),
                    None => view.reload(cx),
                });
            }
        })
        .detach();
        Self {
            backend,
            jobs,
            messages,
            model: SpacesModel::default(),
            held: Held::Nothing,
            focus: cx.focus_handle(),
            focus_pending: false,
            warned: HashMap::new(),
            announced: HashMap::new(),
            recovery_asked: HashSet::new(),
        }
    }

    fn handler(view: &Entity<Self>) -> ActionHandler<SpaceAction> {
        let view = view.clone();
        Rc::new(move |action, cx: &mut App| view.update(cx, |view, cx| view.act(action, cx)))
    }

    pub fn page(view: &Entity<Self>, cx: &App) -> Div {
        space_page(&view.read(cx).model, &Self::handler(view))
    }

    pub fn link_group(view: &Entity<Self>, path: &str, cx: &App) -> Option<Div> {
        space_link_group(&view.read(cx).model, path, &Self::handler(view))
    }

    pub fn dialog(&self) -> Option<&SpaceDialog> {
        self.model.dialog.as_ref()
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.model.loading = true;
        let loading = self.backend.overview();
        self.spawn_tracked(copy::JOB_SPACE_LOADING, loading, cx, |view, outcome, cx| {
            view.model.loading = false;
            match outcome {
                Ok(overview) => {
                    for error in &overview.failures {
                        view.report_error(copy::SPACE_LOAD_FAILED, error, cx);
                    }
                    view.model.overview = Some(overview);
                }
                Err(error) => view.report_error(copy::SPACE_LOAD_FAILED, &error, cx),
            }
        });
        cx.notify();
    }

    pub fn load_link(&mut self, path: String, cx: &mut Context<Self>) {
        if self.model.overview.is_none() && !self.model.loading {
            self.reload(cx);
        }
        let read = path.clone();
        let reading =
            self.backend.call(|service| async move { service.repository_link(read).await });
        self.spawn_tracked(copy::JOB_SPACE_LINK_LOADING, reading, cx, |view, outcome, cx| {
            match outcome {
                Ok(link) => view.model.set_link(path, link),
                Err(error) => view.report_error(copy::SPACE_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn report_error(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
    }

    fn report(
        &self,
        severity: MessageSeverity,
        summary: String,
        detail: String,
        offer: (&'static str, SpaceAction),
        cx: &mut Context<Self>,
    ) {
        let (label, action) = offer;
        let view = cx.weak_entity();
        let action = ToastAction::new(label, move |_, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.act(action.clone(), cx));
            }
        });
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(severity, summary, Some(detail), Some(action), cx)
        });
    }

    fn show(&mut self, step: SpaceStep) {
        self.model.dialog = Some(SpaceDialog::new(step));
        self.focus_pending = true;
    }

    fn end_dialog(&mut self) {
        self.model.dialog = None;
        self.held = Held::Nothing;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.model.dialog.as_ref().is_some_and(SpaceDialog::locked) {
            self.end_dialog();
        }
        cx.notify();
    }

    pub fn act(&mut self, action: SpaceAction, cx: &mut Context<Self>) {
        match action {
            SpaceAction::Open(step) if self.model.dialog.is_none() => self.show(step),
            SpaceAction::NewRecoveryCode(space) if self.model.dialog.is_none() => {
                self.show(SpaceStep::RecoveryCode { space, code: None, forced: false });
                self.run(
                    move |service| async move { new_recovery_code(&service, space).await },
                    move |view, code, _| {
                        view.show(SpaceStep::RecoveryCode {
                            space,
                            code: Some(code),
                            forced: false,
                        })
                    },
                    cx,
                );
            }
            SpaceAction::Open(_) | SpaceAction::NewRecoveryCode(_) => {}
            SpaceAction::OpenSettings(page) => cx.emit(SpaceSettingsRequested(page)),
            SpaceAction::Reload => self.reload(cx),
            SpaceAction::Sync(space) => self.sync(space, cx),
            SpaceAction::MarkSeen(space, record) => self.mark_seen(space, record, cx),
            SpaceAction::Close => self.close(cx),
            SpaceAction::Submit => self.submit(cx),
            SpaceAction::Copy => {
                if let Some(code) = self.model.dialog.as_ref().and_then(SpaceDialog::shown_code) {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                }
            }
            SpaceAction::Edit(text) => self.change_dialog(|dialog| dialog.edit(text)),
            SpaceAction::Choose(index) => self.change_dialog(|dialog| dialog.choose(index)),
            SpaceAction::ToggleConfirmed => self.change_dialog(SpaceDialog::toggle_confirmed),
        }
        cx.notify();
    }

    fn change_dialog(&mut self, change: impl FnOnce(&mut SpaceDialog)) {
        if let Some(dialog) = &mut self.model.dialog {
            change(dialog);
        }
    }

    fn run<T, F>(
        &mut self,
        work: impl FnOnce(Arc<SpaceService>) -> F,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        self.change_dialog(|dialog| dialog.set_busy(true));
        let working = self.backend.call(work);
        self.spawn_tracked(copy::JOB_SPACE_WORK, working, cx, |view, outcome, cx| {
            view.change_dialog(|dialog| dialog.set_busy(false));
            match outcome {
                Ok(value) => done(view, value, cx),
                Err(error) => {
                    view.report_error(copy::SPACE_WORK_FAILED, &error, cx);
                    if view.dialog().is_some_and(SpaceDialog::ends_on_failure) {
                        view.end_dialog();
                        view.reload(cx);
                    }
                }
            }
        });
    }

    fn finished(&mut self, cx: &mut Context<Self>) {
        self.end_dialog();
        self.reload(cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.model.dialog.as_ref().filter(|dialog| dialog.can_submit()) else {
            return;
        };
        let text: SpaceSecret = Zeroizing::new(dialog.text().trim().to_owned());
        let choice = dialog.choice();
        match dialog.step().clone() {
            SpaceStep::Create => self.create(text, cx),
            SpaceStep::JoinName => self.run(
                |service| async move { service.device_code(&text).await.map(Zeroizing::new) },
                |view, own_code, _| view.show(SpaceStep::JoinCode { own_code }),
                cx,
            ),
            SpaceStep::JoinCode { .. } => {
                self.run(
                    |service| async move {
                        service.read_invitation(&AdmissionCode::decode(&text)?).await
                    },
                    |view, offer, _| {
                        view.show(SpaceStep::JoinConfirm {
                            inviter: offer.inviter(),
                            replaces_stored: offer.replaces_stored(),
                        });
                        view.held = Held::Join(offer);
                    },
                    cx,
                )
            }
            SpaceStep::AddDevice { space } => self.run(
                move |service| async move { service.read_device(space, &text).await },
                move |view, device, _| {
                    let seats = view.model.seats(space);
                    view.show(SpaceStep::Admit { space, device: Arc::new(device), seats });
                },
                cx,
            ),
            SpaceStep::Admit { space, device, seats } => {
                if let Some((seat, _)) = choice.and_then(|index| seats.get(index)) {
                    let seat: Seat = *seat;
                    self.run(
                        move |service| async move {
                            service.admit(space, &device, seat).await?.encode()
                        },
                        |view, code, cx| {
                            view.show(SpaceStep::Admitted { code });
                            view.reload(cx);
                        },
                        cx,
                    );
                }
            }
            SpaceStep::Admitted { .. } => self.end_dialog(),
            SpaceStep::RecoverCode { space } => self.run(
                move |service| async move {
                    service.read_recovery(space, RecoveryKey::from_code(&text)?).await
                },
                move |view, offer, _| {
                    view.show(SpaceStep::RecoverName { space });
                    view.held = Held::Recovery(offer);
                },
                cx,
            ),
            SpaceStep::JoinConfirm { .. }
            | SpaceStep::RecoverName { .. }
            | SpaceStep::RecoveryCode { .. } => self.confirm_held(text, cx),
            SpaceStep::Remove { space, removal, label, .. } => self.run(
                move |service| async move { service.remove(space, removal).await },
                move |view, outcome, cx| {
                    view.report_outcome(space, copy::space_removal_open(&label), &outcome, cx);
                    view.finished(cx);
                },
                cx,
            ),
            SpaceStep::Delete { space, .. } => self.run(
                move |service| async move { service.delete(space).await },
                |view, _, cx| view.finished(cx),
                cx,
            ),
            SpaceStep::Link { path, spaces, moves_from, clones } => {
                if let Some(space) = choice.and_then(|index| spaces.get(index)) {
                    self.link(*space, path, moves_from, !clones.is_empty(), cx);
                }
            }
            SpaceStep::Unlink { path } => {
                let unlinked = path.clone();
                self.run(
                    |service| async move { service.unlink(unlinked).await },
                    |view, _, cx| view.link_changed(path, cx),
                    cx,
                );
            }
            SpaceStep::AllowGit { path } => {
                let allowed = path.clone();
                self.run(
                    |service| async move { service.allow_git_publishing(allowed).await },
                    |view, (), cx| view.link_changed(path, cx),
                    cx,
                );
            }
        }
    }

    fn create(&mut self, label: SpaceSecret, cx: &mut Context<Self>) {
        self.run(
            |service| async move {
                let created = SpaceId::from_hex(&service.create(&label).await?.space_id)?;
                Ok((created, new_recovery_code(&service, created).await))
            },
            |view, (space, code), cx| {
                match code {
                    Ok(code) => view.show(SpaceStep::RecoveryCode {
                        space,
                        code: Some(code),
                        forced: false,
                    }),
                    Err(error) => {
                        view.report_error(copy::SPACE_WORK_FAILED, &error, cx);
                        view.end_dialog();
                    }
                }
                view.reload(cx);
            },
            cx,
        );
    }

    fn confirm_held(&mut self, label: SpaceSecret, cx: &mut Context<Self>) {
        match std::mem::take(&mut self.held) {
            Held::Join(offer) => self.run(
                |service| async move { service.join(offer).await },
                |view, _, cx| view.finished(cx),
                cx,
            ),
            Held::Recovery(offer) => self.run(
                |service| async move { service.recover(offer, &label).await },
                |view, recovered, cx| {
                    if let Some(SpaceStep::RecoverName { space }) =
                        view.dialog().map(|dialog| dialog.step().clone())
                    {
                        let code = Some(recovered.key().to_code());
                        view.show(SpaceStep::RecoveryCode { space, code, forced: true });
                        view.held = Held::Replacement(recovered);
                    }
                    view.reload(cx);
                },
                cx,
            ),
            Held::Replacement(recovered) => self.run(
                |service| async move { service.replace_recovery(recovered).await },
                |view, _, cx| view.finished(cx),
                cx,
            ),
            Held::Nothing => self.set_recovery(cx),
        }
    }

    fn set_recovery(&mut self, cx: &mut Context<Self>) {
        let Some(SpaceStep::RecoveryCode { space, code: Some(code), forced: false }) =
            self.dialog().map(|dialog| dialog.step().clone())
        else {
            return;
        };
        self.run(
            move |service| async move {
                service.set_recovery(space, Some(&RecoveryKey::from_code(&code)?)).await
            },
            move |view, outcome, cx| {
                view.report_outcome(space, copy::space_attention(space), &outcome, cx);
                view.recovery_asked.remove(&space);
                view.finished(cx);
            },
            cx,
        );
    }

    fn link(
        &mut self,
        space: SpaceId,
        path: String,
        moves_from: Option<SpaceId>,
        clones_confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let linked = path.clone();
        self.run(
            move |service| async move {
                match service.link(space, linked, clones_confirmed, moves_from).await {
                    Err(Error::RelaySpace {
                        reason: RelaySpaceError::LinkedElsewhere { space: other },
                    }) if moves_from.is_none() => Ok(Err(SpaceId::from_bytes(other))),
                    outcome => outcome.map(Ok),
                }
            },
            |view, answer, cx| match answer {
                Ok(outcome) if outcome.linked => view.link_changed(path, cx),
                Ok(outcome) => view.change_dialog(|dialog| dialog.ask_about_clones(outcome)),
                Err(other) => view.change_dialog(|dialog| dialog.ask_about_move(other)),
            },
            cx,
        );
    }

    fn link_changed(&mut self, path: String, cx: &mut Context<Self>) {
        self.finished(cx);
        self.load_link(path, cx);
    }

    fn report_outcome(
        &self,
        space: SpaceId,
        summary: String,
        outcome: &AdminOutcome,
        cx: &mut Context<Self>,
    ) {
        let mut lines =
            copy::space_cut_lines(outcome.access_refused.as_ref(), outcome.access_pending.as_ref());
        lines.extend(copy::space_held_line(&outcome.held));
        self.warn(space, summary, &lines, cx);
    }

    fn warn(&self, space: SpaceId, summary: String, lines: &[String], cx: &mut Context<Self>) {
        if !lines.is_empty() {
            self.report(
                MessageSeverity::Warning,
                summary,
                lines.join(copy::DETAIL_SEPARATOR),
                (copy::SPACE_RETRY, SpaceAction::Sync(space)),
                cx,
            );
        }
    }

    fn sync(&mut self, space: SpaceId, cx: &mut Context<Self>) {
        self.warned.remove(&space);
        let syncing = self.backend.call(move |service| async move { service.sync(space).await });
        self.spawn_tracked(copy::JOB_SPACE_SYNC, syncing, cx, move |view, outcome, cx| {
            let event = match outcome {
                Ok(report) => SpaceEvent::Synced(report),
                Err(error) => SpaceEvent::Failed(error),
            };
            view.noticed(SpaceNotice { space, event }, cx);
        });
    }

    fn mark_seen(&mut self, space: SpaceId, record: RecordId, cx: &mut Context<Self>) {
        let marking =
            self.backend.call(move |service| async move { service.mark_seen(space, record).await });
        self.spawn_tracked(copy::JOB_SPACE_WORK, marking, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report_error(copy::SPACE_WORK_FAILED, &error, cx);
            }
        });
    }

    fn noticed(&mut self, notice: SpaceNotice, cx: &mut Context<Self>) {
        let SpaceNotice { space, event } = notice;
        let state = match event {
            SpaceEvent::Synced(report) => self.synced(space, report, cx),
            SpaceEvent::Failed(error) => self.failed(space, &error, cx),
            SpaceEvent::Stopped(error) => self.stopped(space, &error, cx),
        };
        self.model.set_state(space, state);
        cx.notify();
    }

    fn failed(&self, space: SpaceId, error: &Error, cx: &mut Context<Self>) -> SpaceState {
        if relay_space_reason(error) == Some(RelaySpaceError::Busy) {
            return SpaceState::Busy;
        }
        self.report(
            MessageSeverity::Error,
            copy::space_sync_failed(space),
            error.to_string(),
            (copy::SPACE_RETRY, SpaceAction::Sync(space)),
            cx,
        );
        SpaceState::Failed
    }

    fn stopped(&self, space: SpaceId, error: &Error, cx: &mut Context<Self>) -> SpaceState {
        let open_page = (copy::SPACE_OPEN_PAGE, SpaceAction::OpenSettings(ManagedPage::TeamSpace));
        let (summary, step, offer) = match relay_space_reason(error) {
            Some(RelaySpaceError::DeviceRemoved) => (
                copy::space_device_removed(space),
                copy::SPACE_DEVICE_REMOVED_STEP.to_owned(),
                open_page,
            ),
            Some(RelaySpaceError::Relay(RelayRefusal::Forbidden)) => (
                copy::space_account_refused(space),
                copy::SPACE_ACCOUNT_REFUSED_STEP.to_owned(),
                (copy::SPACE_OPEN_ACCOUNTS, SpaceAction::OpenSettings(ManagedPage::GitAccounts)),
            ),
            _ => (copy::space_stopped(space), error.to_string(), open_page),
        };
        self.report(MessageSeverity::Error, summary, step, offer, cx);
        SpaceState::Failed
    }

    fn synced(
        &mut self,
        space: SpaceId,
        report: SpaceReport,
        cx: &mut Context<Self>,
    ) -> SpaceState {
        if report.outcome.published + report.outcome.pulled.merged > 0 {
            let finished = self.jobs.update(cx, |jobs, cx| {
                let job = jobs.start(copy::JOB_SPACE_SYNCED, cx);
                jobs.finish(job, JobOutcome::Finished, cx)
            });
            if let Err(error) = finished {
                self.report_error(copy::JOB_UNTRACKED, &error, cx);
            }
        }
        let lines = copy::space_report_lines(&report);
        if self.warned.get(&space) != Some(&lines) {
            self.warn(space, copy::space_attention(space), &lines, cx);
            self.warned.insert(space, lines);
        }
        self.security_notices(space, &report.notices, cx);
        if report.access_refused.is_some() || report.access_pending.is_some() {
            return SpaceState::Waiting;
        }
        SpaceState::Synced
    }

    fn security_notices(&mut self, space: SpaceId, notices: &Notices, cx: &mut Context<Self>) {
        if let Some(last) = notices.changes.last()
            && self.announced.insert(space, last.record) != Some(last.record)
        {
            let lines: Vec<String> = notices.changes.iter().map(copy::space_change_line).collect();
            self.report(
                MessageSeverity::Warning,
                copy::space_list_changed(space),
                lines.join(copy::DETAIL_SEPARATOR),
                (copy::SPACE_MARK_SEEN, SpaceAction::MarkSeen(space, last.record)),
                cx,
            );
            self.reload(cx);
        }
        if !notices.replace_recovery_code {
            self.recovery_asked.remove(&space);
        } else if self.recovery_asked.insert(space) {
            self.report(
                MessageSeverity::Warning,
                copy::SPACE_RECOVERY_PENDING.to_owned(),
                copy::SPACE_RECOVERY_PENDING_DETAIL.to_owned(),
                (copy::SPACE_NEW_RECOVERY, SpaceAction::NewRecoveryCode(space)),
                cx,
            );
        }
    }
}

impl Render for SpacesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = &self.model.dialog else {
            return div().into_any_element();
        };
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        let on_action = Self::handler(&cx.entity());
        deferred(
            dismissable_overlay(
                space_dialog(dialog, self.model.device(), &on_action),
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.close(cx)),
            )
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(&self.focus)
            .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| this.close(cx))),
        )
        .with_priority(theme::MODAL_SHELL_PRIORITY)
        .into_any_element()
    }
}
