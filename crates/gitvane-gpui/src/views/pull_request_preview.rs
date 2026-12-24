use gpui::{
    AnyElement, App, AsyncApp, Context, WeakEntity, WebViewDocument, WebViewEvent, WebViewHandle,
    WebViewMessage, WebViewScript, WebViewUnavailable,
};
use shared_errors::Result;
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_MESSAGE_BYTES, PreviewAdapterSnapshot, PreviewApproval, PreviewIdentity,
    PreviewSessionOutcome,
};
use workspace_runtime::preview::PreviewPairStart;
use workspace_runtime::preview_adapter::{
    PREVIEW_ADAPTER_CHANNEL, adapter_script, files_script, focus_script,
};

use super::RepositoryView;
use super::repository::operations::{push_failure, push_note};
use crate::copy;
use crate::jobs::{JobOutcome, settle, track};
use crate::messages::{MessageKey, MessageKind};
use crate::model::{
    ComparisonAction, PreviewAction, PreviewComponents, PreviewFile, PreviewModel, PreviewSide,
    preview_export_result, preview_pair_refusal, preview_rejection_line,
};
use crate::organisms::{PreviewDock, RepositoryPullRequestsHandler, preview_configuration_dialog};
use crate::runtime::{RepositoryRuntime, RuntimeFuture};
use crate::theme;

const PREVIEW_SIDES: [PreviewSide; 2] = [PreviewSide::Head, PreviewSide::Base];

type PageKey = (PreviewIdentity, u64);

struct PreviewPage {
    key: PageKey,
    view: Option<WebViewHandle>,
    components: PreviewComponents,
}

impl PreviewPage {
    fn focus(&self, instance: Option<String>) {
        if let (Some(view), Some(instance)) = (&self.view, instance) {
            view.run_script(&focus_script(&instance));
        }
    }

    fn send_files(&self, changed: &[String]) {
        if let Some(view) = &self.view {
            view.run_script(&files_script(self.components.source_prefix(), changed));
        }
    }
}

struct ReviewedFiles {
    sequence: u64,
    files: Vec<PreviewFile>,
    selected: Option<PreviewFile>,
}

impl ReviewedFiles {
    fn changed(&self, side: PreviewSide) -> Vec<String> {
        self.files.iter().filter_map(|file| file.on(side)).map(str::to_owned).collect()
    }

    fn selected_path(&self, side: PreviewSide) -> Option<String> {
        self.selected.as_ref()?.on(side).map(str::to_owned)
    }
}

#[derive(Default)]
pub(crate) struct PreviewPages {
    head: Option<PreviewPage>,
    base: Option<PreviewPage>,
    shown: PreviewSide,
    reviewed: Option<ReviewedFiles>,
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

    fn current(&mut self, side: PreviewSide, key: &PageKey) -> Option<&mut PreviewPage> {
        self.side_mut(side).as_mut().filter(|page| page.key == *key)
    }
}

#[derive(Clone, Copy)]
struct PreviewRun {
    side: PreviewSide,
    stopping: bool,
}

async fn stop_if_left<T, H: 'static>(
    view: WeakEntity<H>,
    runtime: RepositoryRuntime,
    identities: Vec<PreviewIdentity>,
    starting: RuntimeFuture<T>,
) -> Result<T> {
    let mut outcome = starting.await;
    if view.upgrade().is_none() {
        for identity in identities {
            let closed = runtime.preview_close(identity).await;
            outcome = outcome.and_then(|started| closed.map(|()| started));
        }
    }
    outcome
}

macro_rules! preview_controller {
    ($host:ty) => {
        impl $host {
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
                    PreviewAction::Inspect => self.preview_modal_open = true,
                    PreviewAction::Dismiss => {
                        self.preview_modal_open = false;
                        self.preview_action(PreviewSide::Head, PreviewAction::Close, cx);
                        return;
                    }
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
                                PreviewApproval::Hosts => (
                                    copy::JOB_ALLOWING_PREVIEW_HOSTS,
                                    copy::PREVIEW_ALLOW_HOSTS_FAILED,
                                ),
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
                    PreviewAction::Configure => {
                        if model.begin_configure() {
                            self.finish_preview(
                                run,
                                copy::JOB_READING_PREVIEW_CONFIGURATION,
                                copy::PREVIEW_CONFIGURE_READ_FAILED,
                                runtime.preview_configuration_has_comments(path),
                                PreviewModel::apply_form,
                                cx,
                            );
                        }
                    }
                    PreviewAction::Edit(field, text) => model.edit_form(field, text),
                    PreviewAction::CancelEdit => model.cancel_form(),
                    PreviewAction::Save => match model.begin_save() {
                        Some(Ok((identity, edit))) => self.finish_preview(
                            run,
                            copy::JOB_CONFIGURING_PREVIEW,
                            copy::PREVIEW_CONFIGURE_FAILED,
                            runtime.preview_edit(path, identity, edit),
                            PreviewModel::apply_open,
                            cx,
                        ),
                        Some(Err(rejection)) => self.refuse(preview_rejection_line(rejection), cx),
                        None => {}
                    },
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
                    PreviewAction::Show => {
                        self.preview_pages.shown = side;
                        self.reveal_preview_file(side);
                    }
                    PreviewAction::Locate(step) => {
                        let selected =
                            self.reviewed_files().and_then(|reviewed| reviewed.selected_path(side));
                        if let (Some(path), Some(page)) =
                            (selected, self.preview_pages.side_mut(side).as_mut())
                        {
                            let instance = page.components.step(&path, step);
                            page.focus(instance);
                        }
                    }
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

            pub fn preview_modal(
                &self,
                on_action: &RepositoryPullRequestsHandler,
            ) -> Option<AnyElement> {
                if !self.preview_modal_open
                    || PREVIEW_SIDES.into_iter().any(|side| {
                        self.repository_pull_requests.preview_side(side).form().is_some()
                    })
                {
                    return None;
                }
                let preview = self.repository_pull_requests.preview_panel();
                let comparison = self.repository_pull_requests.comparison_view();
                Some(crate::organisms::pull_request_preview_modal(
                    preview.as_ref(),
                    comparison.as_ref(),
                    &self.preview_form_focus,
                    on_action,
                ))
            }

            pub fn preview_form(
                &self,
                on_action: &RepositoryPullRequestsHandler,
            ) -> Option<AnyElement> {
                PREVIEW_SIDES.into_iter().find_map(|side| {
                    let form = self.repository_pull_requests.preview_side(side).form()?;
                    Some(preview_configuration_dialog(
                        form,
                        side,
                        &self.preview_form_focus,
                        on_action,
                    ))
                })
            }

            fn reviewed_files(&self) -> Option<&ReviewedFiles> {
                let head = self.repository_pull_requests.preview_side(PreviewSide::Head);
                self.preview_pages
                    .reviewed
                    .as_ref()
                    .filter(|reviewed| head.is_current(reviewed.sequence))
            }

            fn reveal_preview_file(&mut self, side: PreviewSide) {
                let selected =
                    self.reviewed_files().and_then(|reviewed| reviewed.selected_path(side));
                if let (Some(path), Some(page)) =
                    (selected, self.preview_pages.side_mut(side).as_mut())
                {
                    let instance = page.components.reveal(&path);
                    page.focus(instance);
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
                        let closed =
                            track(&jobs, &messages, copy::JOB_STOPPING_PREVIEW, closing, cx).await;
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
                        let ended = view
                            .update(cx, |view, cx| view.preview_polled(side, sequence, polled, cx));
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
                *page = live.clone().map(|key| PreviewPage {
                    key,
                    view: None,
                    components: PreviewComponents::new(String::new()),
                });
                self.sync_preview_line(copy::PREVIEW_COMPONENTS_GROUP, side, None, cx);
                let Some(key) = live else {
                    return;
                };
                let opening = self.runtime.preview_page_address(key.0.clone(), key.1);
                self.spawn_tracked(
                    copy::JOB_OPENING_PREVIEW_PAGE,
                    opening,
                    cx,
                    move |view, address, cx| view.show_preview_page(side, key, address, cx),
                );
            }

            fn show_preview_page(
                &mut self,
                side: PreviewSide,
                key: PageKey,
                address: Result<Option<(String, String)>>,
                cx: &mut Context<Self>,
            ) {
                let Some(page) = self.preview_pages.current(side, &key) else {
                    return;
                };
                let opened = match address {
                    Ok(address) => address.and_then(|(url, source_prefix)| {
                        page.components = PreviewComponents::new(source_prefix);
                        let script = WebViewScript {
                            source: adapter_script(),
                            channel: PREVIEW_ADAPTER_CHANNEL.to_owned(),
                            message_limit: MAX_PREVIEW_ADAPTER_MESSAGE_BYTES,
                        };
                        WebViewHandle::new(&url, Some(script))
                    }),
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
                        if event != WebViewEvent::Document {
                            view.update(cx, |view, cx| {
                                view.preview_page_event(side, &key, event, cx)
                            });
                            continue;
                        }
                        let document = events.take_document();
                        let number = document.number;
                        let reading = view.update(cx, |view, cx| {
                            view.read_preview_page(side, &key, document, cx)
                        });
                        drop(view);
                        if let Some(reading) = reading {
                            let outcome = reading.await;
                            let Some(view) = this.upgrade() else {
                                return;
                            };
                            view.update(cx, |view, cx| {
                                view.settle_preview_page(side, &key, (number, outcome), cx);
                            });
                        }
                        cx.background_executor().timer(theme::PREVIEW_REPORT_INTERVAL).await;
                    }
                })
                .detach();
            }

            fn read_preview_page(
                &mut self,
                side: PreviewSide,
                key: &PageKey,
                document: WebViewDocument,
                cx: &mut Context<Self>,
            ) -> Option<RuntimeFuture<PreviewAdapterSnapshot>> {
                let components = &mut self.preview_pages.current(side, key)?.components;
                components.begin_document(document.number);
                cx.notify();
                let message = match document.message.filter(|_| !components.ended())? {
                    WebViewMessage::Text(text) => text,
                    WebViewMessage::Refused => String::new(),
                };
                let changed = self.reviewed_files()?.changed(side);
                let page = self.preview_pages.current(side, key)?;
                if page.components.greet() {
                    page.send_files(&changed);
                }
                let prefix = page.components.source_prefix().to_owned();
                Some(self.runtime.preview_report(prefix, message, changed))
            }

            fn settle_preview_page(
                &mut self,
                side: PreviewSide,
                key: &PageKey,
                (document, outcome): (u64, Result<PreviewAdapterSnapshot>),
                cx: &mut Context<Self>,
            ) {
                let Some(page) = self.preview_pages.current(side, key) else {
                    return;
                };
                if let Err(error) = page.components.settle(document, outcome) {
                    let failure = Some((copy::PREVIEW_COMPONENTS_FAILED, Some(error.to_string())));
                    self.sync_preview_line(copy::PREVIEW_COMPONENTS_GROUP, side, failure, cx);
                }
                self.publish_preview_page(side, key, cx);
                if self.preview_pages.shown == side {
                    self.reveal_preview_file(side);
                }
                cx.notify();
            }

            fn publish_preview_page(
                &mut self,
                side: PreviewSide,
                key: &PageKey,
                cx: &mut Context<Self>,
            ) {
                let Some(changed) = self.reviewed_files().map(|reviewed| reviewed.changed(side))
                else {
                    return;
                };
                let Some(snapshot) = self
                    .preview_pages
                    .current(side, key)
                    .and_then(|page| page.components.begin_publish())
                else {
                    return;
                };
                let key = key.clone();
                let publishing = self.runtime.preview_publish(key.clone(), snapshot, changed);
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let published = publishing.await;
                    if published.is_ok() {
                        cx.background_executor().timer(theme::PREVIEW_PUBLISH_INTERVAL).await;
                    }
                    let Some(view) = this.upgrade() else {
                        return;
                    };
                    view.update(cx, |view, cx| {
                        let Some(page) = view.preview_pages.current(side, &key) else {
                            return;
                        };
                        match published {
                            Ok(_) => {
                                page.components.end_publish();
                                view.publish_preview_page(side, &key, cx);
                            }
                            Err(error) => {
                                view.report_operation_error(
                                    copy::PREVIEW_MAPPING_FAILED,
                                    &error,
                                    cx,
                                );
                            }
                        }
                    });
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
                let Some(page) = self.preview_pages.current(side, key) else {
                    return;
                };
                let line = match event {
                    WebViewEvent::Started => None,
                    WebViewEvent::Finished | WebViewEvent::Document => return,
                    WebViewEvent::Failed => Some(copy::PREVIEW_PAGE_FAILED),
                    WebViewEvent::Refused => Some(copy::PREVIEW_PAGE_REFUSED),
                    WebViewEvent::Crashed => Some(copy::PREVIEW_PAGE_CRASHED),
                    WebViewEvent::Unavailable(reason) => {
                        page.view = None;
                        cx.notify();
                        Some(match reason {
                            WebViewUnavailable::Platform => copy::PREVIEW_PAGE_UNSUPPORTED,
                            WebViewUnavailable::Outdated => copy::PREVIEW_PAGE_OUTDATED,
                            WebViewUnavailable::Policy => copy::PREVIEW_PAGE_UNRESTRICTED,
                        })
                    }
                };
                let line = line.map(|line| (line, None));
                self.sync_preview_line(copy::PREVIEW_PAGE_GROUP, side, line, cx);
            }

            pub(super) fn refuse(&mut self, summary: &'static str, cx: &mut Context<Self>) {
                self.messages.update(cx, |messages, cx| messages.push(summary, None, cx));
            }

            pub(super) fn comparison_action(
                &mut self,
                action: ComparisonAction,
                cx: &mut Context<Self>,
            ) {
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
                let sequences = PREVIEW_SIDES.map(|side| {
                    (side, self.repository_pull_requests.preview_side(side).sequence())
                });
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
                                for ((side, sequence), session) in
                                    sequences.into_iter().zip(sessions)
                                {
                                    let session = PreviewSessionOutcome::Session(session);
                                    model.preview_side_mut(side).apply_session(sequence, session);
                                }
                                None
                            }
                            Ok(PreviewPairStart::Refused(reason)) => {
                                Some(Ok(preview_pair_refusal(reason)))
                            }
                            Err(error) => Some(Err(error)),
                        };
                        if let Some(refusal) = refusal {
                            let current = sequences.iter().all(|(side, sequence)| {
                                model.preview_side(*side).is_current(*sequence)
                            });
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
                                Err(error) => view.report_operation_error(
                                    copy::PREVIEW_PAIR_REFUSED,
                                    &error,
                                    cx,
                                ),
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
                        let loading =
                            self.runtime.commit_files(self.path.clone(), head, vec![base]);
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
                let line = line.map(|line| (line, None));
                self.sync_preview_line(copy::PREVIEW_UNAVAILABLE_GROUP, side, line, cx);
            }

            fn sync_preview_line(
                &mut self,
                group: &str,
                side: PreviewSide,
                line: Option<(&'static str, Option<String>)>,
                cx: &mut Context<Self>,
            ) {
                let group = self.notice_group(&format!("{group}:{side:?}"));
                self.messages.update(cx, |messages, cx| match line {
                    Some((line, detail)) => {
                        messages.dismiss_group_except(&group, &[line], cx);
                        let key = MessageKey {
                            group,
                            kind: MessageKind::PreviewUnavailable,
                            code: Some(line.to_owned()),
                        };
                        messages.push_keyed(key, line, detail, cx);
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
    };
}

preview_controller!(RepositoryView);
preview_controller!(PullRequestPreviewHost);

pub(crate) struct PullRequestPreviewHost {
    runtime: RepositoryRuntime,
    path: std::path::PathBuf,
    messages: gpui::Entity<crate::messages::MessageCentre>,
    jobs: gpui::Entity<crate::jobs::BackgroundJobs>,
    repository_pull_requests: crate::model::RepositoryPullRequestsModel,
    preview_pages: PreviewPages,
    preview_form_focus: gpui::FocusHandle,
    preview_modal_open: bool,
}

crate::jobs::tracked_view!(PullRequestPreviewHost);

impl PullRequestPreviewHost {
    pub(crate) fn new(
        runtime: RepositoryRuntime,
        path: std::path::PathBuf,
        model: crate::model::RepositoryPullRequestsModel,
        messages: gpui::Entity<crate::messages::MessageCentre>,
        jobs: gpui::Entity<crate::jobs::BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::stop_previews_on_release(cx);
        Self {
            runtime,
            path,
            messages,
            jobs,
            repository_pull_requests: model,
            preview_pages: PreviewPages::default(),
            preview_form_focus: cx.focus_handle(),
            preview_modal_open: false,
        }
    }

    pub(crate) fn refresh(
        &mut self,
        item: &shared_types::pull_request_ipc::NormalizedPullRequest,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.repository_pull_requests.prepare_preview(item)?;
        self.settle_previews(cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn panels(
        &self,
    ) -> (Option<crate::model::PreviewPanelView>, Option<crate::model::ComparisonView>) {
        (
            self.repository_pull_requests.preview_panel(),
            self.repository_pull_requests.comparison_view(),
        )
    }

    pub(crate) fn handler(entity: &gpui::Entity<Self>) -> RepositoryPullRequestsHandler {
        let entity = entity.clone();
        std::rc::Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| match action {
                crate::model::RepositoryPullRequestsAction::Preview(side, action) => {
                    view.preview_action(side, action, cx)
                }
                crate::model::RepositoryPullRequestsAction::Comparison(action) => {
                    view.comparison_action(action, cx)
                }
                _ => {}
            })
        })
    }

    fn report_operation_error(
        &self,
        summary: &'static str,
        error: &shared_errors::Error,
        cx: &mut Context<Self>,
    ) {
        push_failure(&self.messages, summary, error, cx);
    }

    fn notice_group(&self, group: &str) -> String {
        format!("{group}:{}", self.path.display())
    }
}

impl RepositoryView {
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
        let shown = self.preview_pages.side(side);
        let file = shown
            .and_then(|page| page.components.view(self.reviewed_files()?.selected.as_ref()?, side));
        let page = shown.and_then(|page| page.view.clone());
        Some(PreviewDock { side, panel, compared, comparison, page, file })
    }

    pub fn previews(&self, number: u64) -> bool {
        self.repository_pull_requests.preview_side(PreviewSide::Head).previews(number)
    }

    pub fn needs_reviewed_files(&self, number: u64) -> bool {
        self.previews(number) && self.reviewed_files().is_none()
    }

    pub fn set_reviewed_files(&mut self, files: Vec<PreviewFile>, selected: Option<PreviewFile>) {
        let sequence = self.repository_pull_requests.preview_side(PreviewSide::Head).sequence();
        let known = self.reviewed_files();
        let reselected = known.is_none_or(|known| known.selected != selected);
        let refiled = known.is_none_or(|known| known.files != files);
        let reviewed = ReviewedFiles { sequence, files, selected };
        for side in PREVIEW_SIDES {
            if let Some(page) = self.preview_pages.side_mut(side) {
                if reselected {
                    page.components.reselect();
                }
                if refiled {
                    page.components.refile();
                    page.send_files(&reviewed.changed(side));
                }
            }
        }
        self.preview_pages.reviewed = Some(reviewed);
        self.reveal_preview_file(self.preview_pages.shown);
    }

    pub fn leave_preview(&mut self, number: u64, cx: &mut Context<Self>) {
        let previewed =
            |side: PreviewSide| self.repository_pull_requests.preview_side(side).previews(number);
        if PREVIEW_SIDES.into_iter().any(previewed) {
            self.preview_action(PreviewSide::Head, PreviewAction::Close, cx);
        }
    }
}
