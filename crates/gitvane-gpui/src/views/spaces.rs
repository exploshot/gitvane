use crate::messages::{MessageCentre, MessageSeverity, ToastAction, push_failure, push_severity};
use crate::symbols;
use crate::views::bind;
use std::collections::HashMap;
use std::sync::Arc;
use texts::Caption;

use gitvane_core::space_service::{RepositoryLink, SpaceService, recovery_code_item};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, Entity, EventEmitter, Render, WeakEntity, Window, div,
};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use team_docs::{AdmissionCode, SpaceId};
use tokio::sync::broadcast::error::RecvError;
use workspace_runtime::live_spaces::{SpaceEvent, SpaceNotice, SpaceReport};
use workspace_runtime::space_admin::AdminOutcome;
use workspace_runtime::space_sync::PublishOutcome;

use super::secret_save::{SecretSaveClosed, SecretSaveView};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::{BackgroundJobs, JobOutcome, tracked_view};
use crate::model::{
    ManagedPage, SpaceAction, SpaceDialog, SpaceSecret, SpaceState, SpaceStep, SpacesModel,
};
use crate::molecules::{DialogFocus, forget_copied_secret};
use crate::organisms::{space_dialog, space_link_group, space_link_offer, space_page};
use crate::space_backend::{Held, Next, SpaceBackend, advance, new_recovery_code};

pub struct SpaceSettingsRequested(pub ManagedPage);

impl EventEmitter<SpaceSettingsRequested> for SpacesView {}

type Offer = (&'static str, SpaceAction);

pub struct SpacesView {
    backend: SpaceBackend,
    saver: Entity<SecretSaveView>,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    model: SpacesModel,
    reading: HashMap<String, bool>,
    held: Held,
    focus: DialogFocus,
    focus_pending: bool,
    told: HashMap<SpaceId, Vec<String>>,
    reloads: u64,
}

tracked_view!(SpacesView);

impl SpacesView {
    pub fn new(
        backend: SpaceBackend,
        jobs: Entity<BackgroundJobs>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut notices = backend.live.subscribe();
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
        let passwords = backend.passwords.clone();
        let saver = cx.new(|cx| SecretSaveView::new(passwords, jobs.clone(), messages.clone(), cx));
        cx.observe(&saver, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&saver, |view, _, closed: &SecretSaveClosed, cx| {
            view.saver_closed(closed.saved, cx)
        })
        .detach();
        Self {
            backend,
            saver,
            jobs,
            messages,
            model: SpacesModel::default(),
            reading: HashMap::new(),
            held: Held::Nothing,
            focus: DialogFocus::new(cx),
            focus_pending: false,
            told: HashMap::new(),
            reloads: 0,
        }
    }

    fn handler(view: &Entity<Self>) -> ActionHandler<SpaceAction> {
        bind(view, Self::act)
    }

    pub fn page(view: &Entity<Self>, cx: &App) -> Div {
        space_page(&view.read(cx).model, &Self::handler(view))
    }

    pub fn link_group(view: &Entity<Self>, path: &str, cx: &App) -> Option<Div> {
        space_link_group(&view.read(cx).model, path, &Self::handler(view))
    }

    pub fn link_offer(view: &Entity<Self>, cx: &App) -> AnyElement {
        space_link_offer(&view.read(cx).model, &Self::handler(view))
    }

    pub fn set_open_repository(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.model.open == path {
            return;
        }
        self.model.open = path;
        if self.model.overview.is_some() {
            self.load_open_link(cx);
        }
        cx.notify();
    }

    pub fn load_open_link(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.model.open.clone()
            && !self.model.links.contains_key(&path)
            && !self.reading.contains_key(&path)
        {
            self.load_link(path, cx);
        }
    }

    pub fn is_open(view: Option<&Entity<Self>>, cx: &App) -> bool {
        view.is_some_and(|view| view.read(cx).dialog().is_some())
    }

    pub fn dialog(&self) -> Option<&SpaceDialog> {
        self.model.dialog.as_ref()
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.model.loading = true;
        self.reloads += 1;
        let reload = self.reloads;
        let loading = self.backend.overview();
        self.spawn_tracked(
            copy::JOB_SPACE_LOADING.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.reloads != reload {
                    return;
                }
                view.model.loading = false;
                match outcome {
                    Ok(mut overview) => {
                        for error in &overview.failures {
                            view.report_error(copy::SPACE_LOAD_FAILED, error, cx);
                        }
                        if overview.elsewhere.is_none() {
                            overview.elsewhere =
                                view.model.overview.take().and_then(|shown| shown.elsewhere);
                        }
                        view.model.overview = Some(overview);
                    }
                    Err(error) => view.report_error(copy::SPACE_LOAD_FAILED, &error, cx),
                }
            },
        );
        self.load_open_link(cx);
        cx.notify();
    }

    pub fn load_link(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(stale) = self.reading.get_mut(&path) {
            *stale = true;
            return;
        }
        self.reading.insert(path.clone(), false);
        if self.model.overview.is_none() && !self.model.loading {
            self.reload(cx);
        }
        let read = path.clone();
        let reading =
            self.backend.call(|service| async move { service.repository_link(read).await });
        self.spawn_tracked(
            copy::JOB_SPACE_LINK_LOADING.as_str(),
            reading,
            cx,
            |view, outcome, cx| {
                if view.reading.remove(&path) == Some(true) {
                    return view.load_link(path, cx);
                }
                match outcome {
                    Ok(link) => {
                        view.model.links.insert(path, link);
                    }
                    Err(error) => view.report_error(copy::SPACE_LOAD_FAILED, &error, cx),
                }
            },
        );
    }

    fn report_error(&self, summary: impl Into<Caption>, error: &Error, cx: &mut Context<Self>) {
        let summary: Caption = summary.into();
        push_failure(&self.messages, summary, error, cx);
    }

    fn report(
        &self,
        severity: MessageSeverity,
        summary: String,
        detail: String,
        (label, action): Offer,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        let declined = match action {
            SpaceAction::AnswerProgrammes(space, true) => {
                Some(SpaceAction::AnswerProgrammes(space, false))
            }
            _ => None,
        };
        let act = move |action: &SpaceAction, cx: &mut App| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.act(action.clone(), cx));
            }
        };
        let answer = act.clone();
        let mut action = ToastAction::new(label, move |_, cx| act(&action, cx));
        if let Some(declined) = declined {
            action = action.when_dismissed(move |cx| answer(&declined, cx));
        }
        push_severity(&self.messages, severity, summary, Some(detail), Some(action), cx);
    }

    fn saver_closed(&mut self, saved: bool, cx: &mut Context<Self>) {
        self.focus_pending = self.dialog().is_some();
        if saved {
            self.change_dialog(|dialog| {
                dialog.confirmed |= matches!(dialog.step, SpaceStep::RecoveryCode { .. })
            });
        }
        cx.notify();
    }

    fn save_code(&self, cx: &mut Context<Self>) {
        if let Some(SpaceDialog { step: SpaceStep::RecoveryCode { space, code, .. }, .. }) =
            self.dialog().filter(|dialog| !dialog.busy)
        {
            let item = recovery_code_item(*space, code.clone());
            self.saver.update(cx, |saver, cx| saver.open(item, cx));
        }
    }

    fn show(&mut self, step: SpaceStep, cx: &mut Context<Self>) {
        if matches!(step, SpaceStep::RecoveryCode { .. }) {
            self.saver.update(cx, |saver, cx| saver.refresh(cx));
        }
        self.model.dialog = Some(SpaceDialog::new(step));
        self.focus_pending = true;
    }

    fn end_dialog(&mut self) {
        self.model.dialog = None;
        self.held = Held::Nothing;
    }

    pub fn act(&mut self, action: SpaceAction, cx: &mut Context<Self>) {
        match action {
            SpaceAction::Open(step) => {
                if self.model.dialog.is_none() {
                    self.show(step, cx);
                } else {
                    self.messages.update(cx, |messages, cx| {
                        let line = copy::SPACE_DIALOG_OPEN;
                        messages.push_severity(MessageSeverity::Warning, line, None, None, cx)
                    });
                }
            }
            SpaceAction::NewRecoveryCode(space) => self.prepare(
                move |service| async move { new_recovery_code(&service, space).await },
                cx,
            ),
            SpaceAction::Delete(space) => self.prepare(
                move |service| async move {
                    let deletion = service.deletion(space).await?;
                    Ok(SpaceStep::Delete { space, deletion })
                },
                cx,
            ),
            SpaceAction::OpenSettings(page) => cx.emit(SpaceSettingsRequested(page)),
            SpaceAction::Reload => self.reload(cx),
            SpaceAction::Sync(space) => self.sync(space, cx),
            SpaceAction::MarkSeen(space, record) => {
                let marking = self
                    .backend
                    .call(move |service| async move { service.mark_seen(space, record).await });
                self.spawn_tracked(
                    copy::JOB_SPACE_WORK.as_str(),
                    marking,
                    cx,
                    |view, outcome, cx| {
                        if let Err(error) = outcome {
                            view.report_error(copy::SPACE_WORK_FAILED, &error, cx);
                        }
                    },
                );
            }
            SpaceAction::ShareProgrammes { space, path, shared } => {
                let sharing = self.backend.call(move |service| async move {
                    service.share_programmes(path, shared).await
                });
                self.settle_programmes(space, sharing, cx);
            }
            SpaceAction::AnswerProgrammes(space, shared) => {
                let answering = self.backend.call(move |service| async move {
                    service.answer_programme_question(space, shared).await
                });
                self.settle_programmes(space, answering, cx);
            }
            SpaceAction::ShareCodeIndex(space, shared) => {
                let switching = self.backend.call(move |service| async move {
                    service.set_code_sharing(space, shared).await
                });
                self.spawn_tracked(
                    copy::JOB_SPACE_WORK.as_str(),
                    switching,
                    cx,
                    |view, outcome, cx| match outcome {
                        Ok(()) => view.reload(cx),
                        Err(error) => view.report_error(copy::SPACE_WORK_FAILED, &error, cx),
                    },
                );
            }
            SpaceAction::Close => {
                if !self.dialog().is_some_and(SpaceDialog::locked) {
                    self.end_dialog();
                }
            }
            SpaceAction::SaveCode => self.save_code(cx),
            SpaceAction::Submit => self.submit(cx),
            SpaceAction::Edit(text) => self.change_dialog(|dialog| dialog.text = text),
            SpaceAction::Choose(index) => self.change_dialog(|dialog| dialog.choose(index)),
            SpaceAction::ToggleConfirmed => {
                self.change_dialog(|dialog| dialog.confirmed = !dialog.confirmed)
            }
        }
        cx.notify();
    }

    fn change_dialog(&mut self, change: impl FnOnce(&mut SpaceDialog)) {
        if let Some(dialog) = self.model.dialog.as_mut().filter(|dialog| !dialog.busy) {
            change(dialog);
        }
    }

    fn prepare<F>(&self, work: impl FnOnce(Arc<SpaceService>) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<SpaceStep>> + Send + 'static,
    {
        let preparing = self.backend.call(work);
        self.spawn_tracked(copy::JOB_SPACE_WORK.as_str(), preparing, cx, |view, outcome, cx| {
            match outcome {
                Ok(step) => view.act(SpaceAction::Open(step), cx),
                Err(error) => view.report_error(copy::SPACE_WORK_FAILED, &error, cx),
            }
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.model.dialog.as_mut().filter(|dialog| dialog.can_submit()) else {
            return;
        };
        dialog.busy = true;
        let text = SpaceSecret::new(dialog.text.trim().to_owned());
        let (step, choice) = (dialog.step.clone(), dialog.choice);
        if matches!(step, SpaceStep::JoinCode { .. }) && AdmissionCode::decode(&text).is_ok() {
            forget_copied_secret(&text, cx);
        }
        let held = std::mem::take(&mut self.held);
        let working = self.backend.call(|service| advance(service, step, choice, text, held));
        self.spawn_tracked(copy::JOB_SPACE_WORK.as_str(), working, cx, |view, outcome, cx| {
            match outcome {
                Ok(next) => view.apply(next, cx),
                Err(error) => {
                    if let Some(dialog) = &mut view.model.dialog {
                        dialog.busy = false;
                    }
                    view.report_error(copy::SPACE_WORK_FAILED, &error, cx);
                }
            }
        });
    }

    fn apply(&mut self, next: Next, cx: &mut Context<Self>) {
        let choice = self.dialog().and_then(|dialog| dialog.choice);
        self.end_dialog();
        if let Some((space, summary, outcome)) = next.outcome {
            self.report_outcome(space, summary, &outcome, cx);
        }
        if let Some(error) = next.failure {
            self.report_error(copy::SPACE_WORK_FAILED.as_str(), &error, cx);
        }
        if let Some((space, line, detail)) = next.code_failure {
            let offer = (copy::SPACE_NEW_RECOVERY.as_str(), SpaceAction::NewRecoveryCode(space));
            self.report(MessageSeverity::Error, copy::space_line(space, line), detail, offer, cx);
        }
        if let Some((space, detail)) = next.done {
            let summary = copy::space_line(space, copy::SPACE_VERSION_TAKEN.as_str());
            let offer =
                (copy::SPACE_OPEN_PAGE.as_str(), SpaceAction::OpenSettings(ManagedPage::TeamSpace));
            self.report(MessageSeverity::Info, summary, detail, offer, cx);
        }
        if let Some(space) = next.unshared_notes {
            let summary = copy::space_line(space, copy::SPACE_ATTENTION.as_str());
            let offer =
                (copy::SPACE_OPEN_PAGE.as_str(), SpaceAction::OpenSettings(ManagedPage::TeamSpace));
            let detail = copy::SPACE_NOTES_ELSEWHERE.to_owned();
            self.report(MessageSeverity::Warning, summary, detail, offer, cx);
        }
        if let Some(space) = next.left {
            self.forget(space, cx);
        }
        if let Some(path) = next.link {
            self.load_link(path, cx);
        }
        let changed = matches!(
            next.step,
            None | Some(SpaceStep::Admitted { .. } | SpaceStep::RecoveryCode { .. })
        );
        if changed {
            self.reload(cx);
        }
        if let Some(step) = next.step {
            let asks_again = matches!(step, SpaceStep::Link { .. });
            self.show(step, cx);
            self.held = next.held;
            self.change_dialog(|dialog| dialog.choice = choice.filter(|_| asks_again));
        }
    }

    fn forget(&mut self, space: SpaceId, cx: &mut Context<Self>) {
        self.model.states.remove(&space);
        self.told.remove(&space);
        if let Some(overview) = &mut self.model.overview {
            overview.spaces.retain(|row| row.space != space);
        }
        self.reload_links(space, cx);
    }

    fn settle_programmes(
        &self,
        space: SpaceId,
        answering: impl Future<Output = Result<()>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(
            copy::JOB_SPACE_WORK.as_str(),
            answering,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(()) => view.reload_links(space, cx),
                Err(error) => view.report_error(copy::SPACE_WORK_FAILED, &error, cx),
            },
        );
    }

    fn reload_links(&mut self, space: SpaceId, cx: &mut Context<Self>) {
        let mut linked = Vec::new();
        self.model.links.retain(|path, link| {
            let here = matches!(link, RepositoryLink::Linked { space: held, .. } if *held == space);
            if here {
                linked.push(path.clone());
            }
            !here
        });
        for path in linked {
            self.load_link(path, cx);
        }
    }

    fn outcome_offer(space: SpaceId, outcome: &AdminOutcome) -> Offer {
        match outcome.access_pending.is_some() || !outcome.held.is_empty() {
            true => (copy::SPACE_RETRY.as_str(), SpaceAction::Sync(space)),
            false => {
                (copy::SPACE_OPEN_PAGE.as_str(), SpaceAction::OpenSettings(ManagedPage::TeamSpace))
            }
        }
    }

    fn report_outcome(
        &self,
        space: SpaceId,
        summary: String,
        outcome: &AdminOutcome,
        cx: &mut Context<Self>,
    ) {
        let lines = copy::space_outcome_lines(outcome, |device| self.model.device_name(device));
        if !lines.is_empty() {
            let detail = lines.join(symbols::DETAIL_SEPARATOR);
            let offer = Self::outcome_offer(space, outcome);
            self.report(MessageSeverity::Warning, summary, detail, offer, cx);
        }
    }

    fn sync(&mut self, space: SpaceId, cx: &mut Context<Self>) {
        self.told.remove(&space);
        let syncing = self.backend.call(move |service| async move { service.sync(space).await });
        self.spawn_tracked(copy::JOB_SPACE_SYNC.as_str(), syncing, cx, move |view, outcome, cx| {
            let event = match outcome {
                Ok(report) => SpaceEvent::Synced(Box::new(report)),
                Err(error) => SpaceEvent::Failed(error),
            };
            view.noticed(SpaceNotice { space, event }, cx);
        });
    }

    fn noticed(&mut self, notice: SpaceNotice, cx: &mut Context<Self>) {
        if self.model.spaces().iter().any(|row| row.space == notice.space) {
            return self.accept(notice, cx);
        }
        let id = notice.space.to_hex();
        let listing = self.backend.call(|service| async move { service.list().await });
        self.spawn_tracked(None, listing, cx, move |view, outcome, cx| match outcome {
            Ok(stored) if stored.iter().all(|space| space.space_id != id) => {}
            Ok(_) => {
                view.accept(notice, cx);
                if view.model.overview.is_some() {
                    view.reload(cx);
                }
            }
            Err(error) => {
                view.report_error(copy::SPACE_LOAD_FAILED, &error, cx);
                view.accept(notice, cx);
            }
        });
    }

    fn accept(&mut self, SpaceNotice { space, event }: SpaceNotice, cx: &mut Context<Self>) {
        let state = match event {
            SpaceEvent::Synced(report) => self.synced(space, *report, cx),
            SpaceEvent::Failed(error) | SpaceEvent::Stopped(error) => {
                self.failed(space, &error, cx)
            }
        };
        self.model.states.insert(space, state);
        cx.notify();
    }

    fn failed(&self, space: SpaceId, error: &Error, cx: &mut Context<Self>) -> SpaceState {
        let reason = match error {
            Error::RelaySpace { reason } => Some(*reason),
            _ => None,
        };
        let (summary, detail, offer) = match reason {
            Some(RelaySpaceError::Busy) => return SpaceState::Busy,
            Some(RelaySpaceError::DeviceRemoved) => (
                copy::space_line(space, copy::SPACE_DEVICE_REMOVED.as_str()),
                copy::SPACE_DEVICE_REMOVED_STEP.to_owned(),
                (copy::SPACE_OPEN_PAGE.as_str(), SpaceAction::OpenSettings(ManagedPage::TeamSpace)),
            ),
            Some(RelaySpaceError::Relay(RelayRefusal::Forbidden)) => (
                copy::space_line(space, copy::SPACE_ACCOUNT_REFUSED.as_str()),
                copy::SPACE_ACCOUNT_REFUSED_STEP.to_owned(),
                (
                    copy::SPACE_OPEN_ACCOUNTS.as_str(),
                    SpaceAction::OpenSettings(ManagedPage::GitAccounts),
                ),
            ),
            Some(RelaySpaceError::OwnerMakesRoom) => (
                copy::space_line(space, copy::SPACE_FULL.as_str()),
                copy::SPACE_FULL_STEP.to_owned(),
                (copy::SPACE_RETRY.as_str(), SpaceAction::Sync(space)),
            ),
            _ => (
                copy::space_line(space, copy::SPACE_SYNC_FAILED.as_str()),
                error.to_string(),
                (copy::SPACE_RETRY.as_str(), SpaceAction::Sync(space)),
            ),
        };
        self.report(MessageSeverity::Error, summary, detail, offer, cx);
        SpaceState::Failed
    }

    fn synced(
        &mut self,
        space: SpaceId,
        report: SpaceReport,
        cx: &mut Context<Self>,
    ) -> SpaceState {
        let SpaceReport { outcome, access_refused, access_pending, dropped_cuts, notices } = report;
        let PublishOutcome { pulled, published, held, unread, oversized, .. } = outcome;
        let outcome = AdminOutcome { access_refused, access_pending, dropped_cuts, held };
        if published + pulled.merged > 0 {
            let finished = self.jobs.update(cx, |jobs, cx| {
                let job = jobs.start(copy::JOB_SPACE_SYNCED.as_str(), cx);
                jobs.finish(job, JobOutcome::Finished, cx)
            });
            if let Err(error) = finished {
                self.report_error(copy::JOB_UNTRACKED.as_str(), &error, cx);
            }
        }
        let mut lines =
            copy::space_outcome_lines(&outcome, |device| self.model.device_name(device));
        lines.extend(unread.iter().map(copy::space_unread_line));
        lines.extend(oversized.iter().map(copy::space_oversized_line));
        lines.extend(copy::space_pull_lines(&pulled));
        let mut news = vec![(
            copy::space_line(space, copy::SPACE_ATTENTION.as_str()),
            lines,
            Self::outcome_offer(space, &outcome),
        )];
        if let Some(last) = notices.changes.last() {
            let lines = notices.changes.iter().map(copy::space_change_line).collect();
            let seen = (copy::SPACE_MARK_SEEN.as_str(), SpaceAction::MarkSeen(space, last.record));
            news.push((copy::space_line(space, copy::SPACE_LIST_CHANGED.as_str()), lines, seen));
        }
        if notices.replace_recovery_code {
            let lines = vec![copy::SPACE_RECOVERY_USED.to_owned()];
            let replace = (copy::SPACE_NEW_RECOVERY.as_str(), SpaceAction::NewRecoveryCode(space));
            news.push((
                copy::space_line(space, copy::SPACE_RECOVERY_PENDING.as_str()),
                lines,
                replace,
            ));
        }
        if notices.share_programmes {
            let lines = vec![copy::SPACE_PROGRAMMES_QUESTION.to_owned()];
            let share =
                (copy::SPACE_SHARE_PROGRAMMES.as_str(), SpaceAction::AnswerProgrammes(space, true));
            news.push((
                copy::space_line(space, copy::SPACE_PROGRAMMES_HELD.as_str()),
                lines,
                share,
            ));
        }
        let details = |lines: &[String]| lines.join(symbols::DETAIL_SEPARATOR);
        let told = news.iter().map(|(_, lines, _)| details(lines)).collect();
        let before = self.told.insert(space, told);
        news.retain(|(_, lines, _)| {
            let known = before.as_ref().is_some_and(|told| told.contains(&details(lines)));
            !lines.is_empty() && !known
        });
        if !news.is_empty() {
            self.reload(cx);
        }
        for (summary, lines, offer) in news {
            self.report(MessageSeverity::Warning, summary, details(&lines), offer, cx);
        }
        if outcome.access_refused.is_some() || outcome.access_pending.is_some() {
            return SpaceState::Waiting;
        }
        SpaceState::Synced
    }
}

impl Render for SpacesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focus.follow(self.model.dialog.is_some(), window, cx);
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus.trap, cx);
        }
        let on_action = Self::handler(&cx.entity());
        let saver = self.saver.read(cx);
        match &self.model.dialog {
            Some(_) if saver.dialog().is_some() => self.saver.clone().into_any_element(),
            Some(dialog) => {
                let own = self.model.device();
                space_dialog(dialog, own, saver.available(), &self.focus.trap, &on_action)
            }
            None => div().into_any_element(),
        }
    }
}
