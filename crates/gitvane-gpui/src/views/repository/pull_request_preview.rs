use gpui::{App, AsyncApp, Context, WeakEntity, WebViewEvent, WebViewHandle, WebViewUnavailable};
use shared_errors::Result;
use shared_types::preview::{PreviewApproval, PreviewIdentity, PreviewSessionOutcome};
use workspace_runtime::preview::PreviewPairStart;

use super::RepositoryView;
use super::operations::{push_failure, push_note};
use crate::copy;
use crate::jobs::{JobOutcome, settle, track};
use crate::messages::{MessageKey, MessageKind};
use crate::model::{
    ComparisonAction, PreviewAction, PreviewModel, PreviewSide, preview_export_result,
    preview_pair_refusal,
};
use crate::organisms::PreviewDock;
use crate::runtime::{RepositoryRuntime, RuntimeFuture};
use crate::theme;

const PREVIEW_SIDES: [PreviewSide; 2] = [PreviewSide::Head, PreviewSide::Base];

type PageKey = (PreviewIdentity, u64);

struct PreviewPage {
    key: PageKey,
    view: Option<WebViewHandle>,
}

#[derive(Default)]
pub(super) struct PreviewPages {
    head: Option<PreviewPage>,
    base: Option<PreviewPage>,
    shown: PreviewSide,
}

impl PreviewPages {
    fn side(&self, side: PreviewSide) -> Option<&PreviewPage> {
        match side {
            PreviewSide::Head => self.head.as_ref(),
            PreviewSide::Base => self.base.as_ref(),
        }
    }

    fn side_mut(&mut self, side: PreviewSide) -> &mut Option<PreviewPage> {
        match side {
            PreviewSide::Head => &mut self.head,
            PreviewSide::Base => &mut self.base,
        }
    }
}

#[derive(Clone, Copy)]
struct PreviewRun {
    side: PreviewSide,
    stopping: bool,
}

async fn stop_if_left<T>(
    view: WeakEntity<RepositoryView>,
    runtime: RepositoryRuntime,
    identities: Vec<PreviewIdentity>,
    starting: RuntimeFuture<T>,
) -> Result<T> {
    let outcome = starting.await;
    if view.upgrade().is_none() {
        for identity in identities {
            runtime.preview_close(identity).await?;
        }
    }
    outcome
}

impl RepositoryView {
    pub(super) fn preview_action(
        &mut self,
        side: PreviewSide,
        action: PreviewAction,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let run = PreviewRun { side, stopping: action == PreviewAction::Stop };
        let model = self.repository_pull_requests.preview_side_mut(side);
        match action {
            PreviewAction::Open(number) => match model.begin_open(number) {
                Ok(target) => self.finish_preview(
                    run,
                    copy::JOB_OPENING_PREVIEW,
                    copy::PREVIEW_OPEN_FAILED,
                    runtime.preview_open(path, target),
                    PreviewModel::apply_open,
                    cx,
                ),
                Err(summary) => self.refuse(summary, cx),
            },
            PreviewAction::Approve(approval) => {
                if let Some((identity, digest)) = model.begin_approve(approval) {
                    let (job, failure) = match approval {
                        PreviewApproval::Configuration => {
                            (copy::JOB_APPROVING_PREVIEW, copy::PREVIEW_APPROVE_FAILED)
                        }
                        PreviewApproval::Hosts => {
                            (copy::JOB_ALLOWING_PREVIEW_HOSTS, copy::PREVIEW_ALLOW_HOSTS_FAILED)
                        }
                    };
                    self.finish_preview(
                        run,
                        job,
                        failure,
                        runtime.preview_approve(path, identity, digest, approval),
                        PreviewModel::apply_open,
                        cx,
                    );
                }
            }
            PreviewAction::Export => {
                if let Some(proposal) = model.begin_export() {
                    let exported = runtime.preview_export(path, proposal);
                    self.finish_preview(
                        run,
                        copy::JOB_EXPORTING_PREVIEW,
                        copy::PREVIEW_EXPORT_FAILED,
                        async move { preview_export_result(exported.await?) },
                        PreviewModel::apply_export,
                        cx,
                    );
                }
            }
            PreviewAction::Start => {
                if let Some(identity) = model.begin_start() {
                    let left = vec![identity.clone()];
                    let starting = runtime.preview_start(path, identity);
                    self.finish_preview(
                        run,
                        copy::JOB_STARTING_PREVIEW,
                        copy::PREVIEW_START_FAILED,
                        stop_if_left(cx.weak_entity(), runtime, left, starting),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Stop => {
                if let Some((identity, generation)) = model.begin_stop() {
                    self.finish_preview(
                        run,
                        copy::JOB_STOPPING_PREVIEW,
                        copy::PREVIEW_STOP_FAILED,
                        runtime.preview_stop(path, identity, generation),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Refresh => {
                if let Some(identity) = model.begin_refresh() {
                    self.preview_pages.side_mut(side).take_if(|page| page.view.is_none());
                    self.finish_preview(
                        run,
                        copy::JOB_REFRESHING_PREVIEW,
                        copy::PREVIEW_REFRESH_FAILED,
                        runtime.preview_session(path, identity),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Close => {
                self.repository_pull_requests.close_preview(side);
                self.settle_preview(PreviewSide::Base, cx);
            }
            PreviewAction::Show => self.preview_pages.shown = side,
            PreviewAction::Navigate(navigation) => {
                if let Some(view) =
                    self.preview_pages.side(side).and_then(|page| page.view.as_ref())
                {
                    view.navigate(navigation);
                }
            }
        }
        self.settle_preview(side, cx);
        cx.notify();
    }

    pub fn preview_dock(&self, number: u64) -> Option<PreviewDock> {
        let model = &self.repository_pull_requests;
        let head = model
            .preview_side(PreviewSide::Head)
            .panel(None)
            .filter(|panel| panel.number == number)?;
        let mut comparison = model.comparison_view_for(number);
        let base = comparison.as_mut().and_then(|comparison| comparison.base_panel.take());
        let compared = base.is_some();
        let (side, panel) = match (self.preview_pages.shown, base) {
            (PreviewSide::Base, Some(base)) => (PreviewSide::Base, base),
            (PreviewSide::Head | PreviewSide::Base, _) => (PreviewSide::Head, head),
        };
        let page = self.preview_pages.side(side).and_then(|page| page.view.clone());
        Some(PreviewDock { side, panel, compared, comparison, page })
    }

    pub fn leave_preview(&mut self, number: u64, cx: &mut Context<Self>) {
        let previewed =
            |side: PreviewSide| self.repository_pull_requests.preview_side(side).previews(number);
        if PREVIEW_SIDES.into_iter().any(previewed) {
            self.preview_action(PreviewSide::Head, PreviewAction::Close, cx);
        }
    }

    pub(super) fn stop_previews_on_release(cx: &mut Context<Self>) {
        cx.on_release(|view, cx| {
            view.repository_pull_requests.close_preview(PreviewSide::Head);
            view.stop_abandoned_previews(cx);
        })
        .detach();
    }

    pub(super) fn settle_previews(&mut self, cx: &mut Context<Self>) {
        for side in PREVIEW_SIDES {
            self.settle_preview(side, cx);
        }
    }

    fn settle_preview(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        self.stop_abandoned_previews(cx);
        self.sync_preview_message(side, cx);
        self.sync_preview_page(side, cx);
        self.watch_preview(side, cx);
    }

    fn stop_abandoned_previews(&mut self, cx: &mut App) {
        for identity in self.repository_pull_requests.take_abandoned_previews() {
            let closing = self.runtime.preview_close(identity);
            let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
            cx.spawn(async move |cx: &mut AsyncApp| {
                let closed = track(&jobs, &messages, copy::JOB_STOPPING_PREVIEW, closing, cx).await;
                if let Err(error) = closed {
                    push_failure(&messages, copy::PREVIEW_STOP_FAILED, &error, cx);
                }
            })
            .detach();
        }
    }

    fn watch_preview(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let model = self.repository_pull_requests.preview_side_mut(side);
        let sequence = model.sequence();
        let Some(identity) = model.begin_watch() else {
            return;
        };
        let (runtime, path) = (self.runtime.clone(), self.path.clone());
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let job = jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_RUNNING_PREVIEW, cx));
            let outcome = loop {
                cx.background_executor().timer(theme::PREVIEW_POLL_INTERVAL).await;
                let polled = runtime.preview_session(path.clone(), identity.clone()).await;
                let Some(view) = this.upgrade() else {
                    break JobOutcome::Finished;
                };
                let ended =
                    view.update(cx, |view, cx| view.preview_polled(side, sequence, polled, cx));
                if let Some(outcome) = ended {
                    break outcome;
                }
            };
            settle(&jobs, &messages, job, outcome, cx);
        })
        .detach();
    }

    fn preview_polled(
        &mut self,
        side: PreviewSide,
        sequence: u64,
        polled: Result<PreviewSessionOutcome>,
        cx: &mut Context<Self>,
    ) -> Option<JobOutcome> {
        let model = self.repository_pull_requests.preview_side_mut(side);
        if !model.is_current(sequence) {
            return Some(JobOutcome::Finished);
        }
        let session = match polled {
            Ok(session) => session,
            Err(error) => {
                model.end_watch(sequence);
                *self.preview_pages.side_mut(side) = None;
                cx.notify();
                self.report_operation_error(copy::PREVIEW_REFRESH_FAILED, &error, cx);
                return Some(JobOutcome::Failed);
            }
        };
        let changed = model.apply_poll(sequence, session);
        let ended = (!model.watched(sequence)).then(|| {
            model.end_watch(sequence);
            if model.failed() { JobOutcome::Failed } else { JobOutcome::Finished }
        });
        if changed {
            self.settle_preview(side, cx);
            cx.notify();
        }
        ended
    }

    fn sync_preview_page(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let live = self.repository_pull_requests.preview_side(side).live_page();
        let page = self.preview_pages.side_mut(side);
        if page.as_ref().map(|page| &page.key) == live.as_ref() {
            return;
        }
        *page = live.clone().map(|key| PreviewPage { key, view: None });
        let Some(key) = live else {
            return;
        };
        let opening = self.runtime.preview_page_url(key.0.clone(), key.1);
        self.spawn_tracked(copy::JOB_OPENING_PREVIEW_PAGE, opening, cx, move |view, url, cx| {
            view.show_preview_page(side, key, url, cx);
        });
    }

    fn show_preview_page(
        &mut self,
        side: PreviewSide,
        key: PageKey,
        url: Result<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        let page = self.preview_pages.side_mut(side).as_mut();
        let Some(page) = page.filter(|page| page.key == key) else {
            return;
        };
        let opened = match url {
            Ok(url) => url.as_deref().and_then(WebViewHandle::new),
            Err(error) => {
                return self.report_operation_error(copy::PREVIEW_PAGE_MISSING, &error, cx);
            }
        };
        let Some((handle, mut events)) = opened else {
            return self.refuse(copy::PREVIEW_PAGE_MISSING, cx);
        };
        page.view = Some(handle);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(event) = events.next().await {
                let Some(view) = this.upgrade() else {
                    return;
                };
                view.update(cx, |view, cx| view.preview_page_event(side, &key, event, cx));
            }
        })
        .detach();
    }

    fn preview_page_event(
        &mut self,
        side: PreviewSide,
        key: &PageKey,
        event: WebViewEvent,
        cx: &mut Context<Self>,
    ) {
        let page = self.preview_pages.side_mut(side).as_mut();
        let Some(page) = page.filter(|page| page.key == *key) else {
            return;
        };
        let line = match event {
            WebViewEvent::Started => None,
            WebViewEvent::Finished => return,
            WebViewEvent::Failed => Some(copy::PREVIEW_PAGE_FAILED),
            WebViewEvent::Refused => Some(copy::PREVIEW_PAGE_REFUSED),
            WebViewEvent::Crashed => Some(copy::PREVIEW_PAGE_CRASHED),
            WebViewEvent::Unavailable(reason) => {
                page.view = None;
                cx.notify();
                Some(match reason {
                    WebViewUnavailable::Platform => copy::PREVIEW_PAGE_UNSUPPORTED,
                    WebViewUnavailable::Policy => copy::PREVIEW_PAGE_UNRESTRICTED,
                })
            }
        };
        self.sync_preview_line(copy::PREVIEW_PAGE_GROUP, side, line, cx);
    }

    fn refuse(&mut self, summary: &'static str, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| messages.push(summary, None, cx));
    }

    pub(super) fn comparison_action(&mut self, action: ComparisonAction, cx: &mut Context<Self>) {
        match action {
            ComparisonAction::Pin(number) => self.pin_comparison(number, cx),
            ComparisonAction::Start => self.start_preview_pair(cx),
            ComparisonAction::Close => self.close_comparison(cx),
        }
        cx.notify();
    }

    fn close_comparison(&mut self, cx: &mut Context<Self>) {
        self.repository_pull_requests.comparison_mut().close();
        self.settle_preview(PreviewSide::Base, cx);
    }

    fn start_preview_pair(&mut self, cx: &mut Context<Self>) {
        let Some(identities) = self.repository_pull_requests.begin_pair_start() else {
            return;
        };
        let sequences = PREVIEW_SIDES
            .map(|side| (side, self.repository_pull_requests.preview_side(side).sequence()));
        let left = identities.to_vec();
        let starting = self.runtime.preview_start_pair(self.path.clone(), identities);
        let starting = stop_if_left(cx.weak_entity(), self.runtime.clone(), left, starting);
        self.settle_previews(cx);
        self.spawn_tracked(
            copy::JOB_STARTING_PREVIEW_PAIR,
            starting,
            cx,
            move |view, outcome, cx| {
                let model = &mut view.repository_pull_requests;
                let refusal = match outcome {
                    Ok(PreviewPairStart::Started(sessions)) => {
                        for ((side, sequence), session) in sequences.into_iter().zip(sessions) {
                            let session = PreviewSessionOutcome::Session(session);
                            model.preview_side_mut(side).apply_session(sequence, session);
                        }
                        None
                    }
                    Ok(PreviewPairStart::Refused(reason)) => Some(Ok(preview_pair_refusal(reason))),
                    Err(error) => Some(Err(error)),
                };
                if let Some(refusal) = refusal {
                    let current = sequences
                        .iter()
                        .all(|(side, sequence)| model.preview_side(*side).is_current(*sequence));
                    for (side, sequence) in sequences {
                        model.preview_side_mut(side).fail(sequence);
                    }
                    match refusal {
                        Ok(reason) if current => push_note(
                            &view.messages,
                            copy::PREVIEW_PAIR_REFUSED,
                            Some(reason.to_owned()),
                            cx,
                        ),
                        Ok(_) => {}
                        Err(error) => {
                            view.report_operation_error(copy::PREVIEW_PAIR_REFUSED, &error, cx)
                        }
                    }
                }
                view.settle_previews(cx);
                cx.notify();
            },
        );
    }

    fn pin_comparison(&mut self, number: u64, cx: &mut Context<Self>) {
        let pinned = self
            .repository_pull_requests
            .preview_side(PreviewSide::Head)
            .target(number)
            .cloned()
            .ok_or(copy::REVIEW_PREVIEW_TARGET_MISSING)
            .and_then(|head| {
                self.repository_pull_requests.comparison_mut().begin_pair(number, &head)
            });
        match pinned {
            Ok((base, head, sequence)) => {
                let loading = self.runtime.commit_files(self.path.clone(), head, vec![base]);
                self.spawn_tracked(
                    copy::JOB_LOADING_PREVIEW_COMPARISON,
                    loading,
                    cx,
                    move |view, outcome, cx| {
                        let comparison = view.repository_pull_requests.comparison_mut();
                        if let Err(error) = comparison.apply_changed(sequence, outcome) {
                            view.close_comparison(cx);
                            view.report_operation_error(
                                copy::PREVIEW_COMPARISON_FAILED,
                                &error,
                                cx,
                            );
                        }
                    },
                );
                self.preview_action(PreviewSide::Base, PreviewAction::Open(number), cx);
            }
            Err(summary) => self.refuse(summary, cx),
        }
    }

    fn sync_preview_message(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let line = self.repository_pull_requests.preview_side(side).unavailable_message();
        self.sync_preview_line(copy::PREVIEW_UNAVAILABLE_GROUP, side, line, cx);
    }

    fn sync_preview_line(
        &mut self,
        group: &str,
        side: PreviewSide,
        line: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let group = self.notice_group(&format!("{group}:{side:?}"));
        self.messages.update(cx, |messages, cx| match line {
            Some(line) => {
                messages.dismiss_group_except(&group, &[line], cx);
                let key = MessageKey {
                    group,
                    kind: MessageKind::PreviewUnavailable,
                    code: Some(line.to_owned()),
                };
                messages.push_keyed(key, line, None, cx);
            }
            None => messages.dismiss_group(&group, cx),
        });
    }

    fn finish_preview<T: 'static>(
        &mut self,
        run: PreviewRun,
        job: &'static str,
        failure: &'static str,
        request: impl Future<Output = Result<T>> + 'static,
        apply: fn(&mut PreviewModel, u64, T),
        cx: &mut Context<Self>,
    ) {
        let sequence = self.repository_pull_requests.preview_side(run.side).sequence();
        self.spawn_tracked(job, request, cx, move |view, outcome, cx| {
            let model = view.repository_pull_requests.preview_side_mut(run.side);
            let current = model.is_current(sequence);
            let error = outcome
                .map(|value| apply(model, sequence, value))
                .inspect_err(|_| model.fail(sequence))
                .err();
            view.settle_preview(run.side, cx);
            if let Some(error) = error.filter(|_| current || run.stopping) {
                view.report_operation_error(failure, &error, cx);
            }
            cx.notify();
        });
    }
}
