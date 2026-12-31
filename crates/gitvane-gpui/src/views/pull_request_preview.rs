use crate::element_ids;
use crate::messages::{
    MessageKey, MessageKind, MessageSeverity, ToastAction, dismiss_group, push_failure, push_note,
};
use crate::organisms::modal_around;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use texts::Caption;

use gpui::{
    AnyElement, App, AsyncApp, Context, EntityId, WeakEntity, WebViewDocument, WebViewEvent,
    WebViewHandle, WebViewMessage, WebViewScript, WebViewUnavailable,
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
use workspace_runtime::preview_routes::PreviewFileRoutes;
use workspace_runtime::preview_setup::{PreviewSetup, PreviewSetupChange};

use super::RepositoryView;
use super::external_browser::open_external;
use crate::atoms::action_click;
use crate::copy;
use crate::element_ids::REVIEW_PREVIEW_INSTALL_CONFIRMATION;
use crate::jobs::{
    JobCanceller, JobOutcome, JobTracking, is_cancelled, settle, spawn_tracked_with, track,
};
use crate::model::{
    ComparisonAction, ComparisonView, PreviewAction, PreviewComparison, PreviewComponents,
    PreviewFile, PreviewModel, PreviewPanelView, PreviewPlaces, PreviewSetupAction, PreviewSide,
    PreviewTarget, PreviewViewport, RepositoryPullRequestsAction, halts_preview_page,
    preview_export_result, preview_pair_refusal, preview_rejection_line, reopens_preview_page,
};
use crate::organisms::{
    PreviewDock, RepositoryPullRequestsHandler, discard_confirmation, preview_configuration_dialog,
    preview_setup_dialog,
};
use crate::picker::{file_options, picked_paths};
use crate::runtime::{RepositoryRuntime, RuntimeFuture};
use crate::theme;

const PREVIEW_SIDES: [PreviewSide; 2] = [PreviewSide::Head, PreviewSide::Base];
const PREVIEW_LINE_GROUPS: [&str; 3] = [
    element_ids::PREVIEW_COMPONENTS_GROUP,
    element_ids::PREVIEW_PAGE_GROUP,
    element_ids::PREVIEW_UNAVAILABLE_GROUP,
];

type PageKey = (PreviewIdentity, u64);

struct PreviewPage {
    key: PageKey,
    view: Option<WebViewHandle>,
    components: PreviewComponents,
    loaded: bool,
    routes: Option<(String, PreviewFileRoutes)>,
    indexing: Arc<AtomicBool>,
    halted: bool,
    documented: bool,
    // an app-finds-it-missing-before-anything-ran refusal
    // opens the browser on its own; anything after a page started instead.
    started: bool,
}

impl Drop for PreviewPage {
    fn drop(&mut self) {
        self.indexing.store(true, Ordering::Release);
    }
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
struct PreviewPages {
    head: Option<PreviewPage>,
    base: Option<PreviewPage>,
    shown: PreviewSide,
    viewport: PreviewViewport,
    reviewed: Option<ReviewedFiles>,
    places: PreviewPlaces,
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

async fn stop_if_left<T>(
    view: WeakEntity<PullRequestPreviewHost>,
    runtime: RepositoryRuntime,
    starting: RuntimeFuture<T>,
    owned: fn(&T) -> Vec<(PreviewIdentity, u64)>,
) -> Result<T> {
    let mut outcome = starting.await;
    if view.upgrade().is_none()
        && let Ok(started) = &outcome
    {
        for (identity, generation) in owned(started) {
            let closed = runtime.preview_close(identity, generation).await;
            outcome = outcome.and_then(|started| closed.map(|()| started));
        }
    }
    outcome
}

impl PullRequestPreviewHost {
    pub fn preview_side(&self, side: PreviewSide) -> &PreviewModel {
        match side {
            PreviewSide::Head => &self.preview,
            PreviewSide::Base => &self.comparison.base,
        }
    }

    pub fn preview_side_mut(&mut self, side: PreviewSide) -> &mut PreviewModel {
        match side {
            PreviewSide::Head => &mut self.preview,
            PreviewSide::Base => &mut self.comparison.base,
        }
    }

    pub fn preview_panel(&self) -> Option<PreviewPanelView> {
        self.preview.panel(self.selected)
    }

    pub fn comparison_view_for(&self, number: u64) -> Option<ComparisonView> {
        let view = self.comparison.view(number, self.preview.target(number)?)?;
        let can_start = view.can_close && self.pair_identities().is_some();
        let can_copy = view.can_close && self.configuration_copy().is_some();
        Some(ComparisonView { can_start, can_copy, ..view })
    }

    fn configuration_copy(&self) -> Option<[PreviewIdentity; 2]> {
        let (source, digest) = self.preview.configuration_origin()?;
        let (target, held) = self.comparison.base.configuration_target()?;
        (held != Some(digest)).then(|| [source.clone(), target.clone()])
    }

    fn keep_place(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let Some(page) = self.preview_pages.side(side).filter(|page| page.loaded) else {
            return;
        };
        let Some(route) = page.view.as_ref().and_then(WebViewHandle::route) else {
            return;
        };
        let identity = page.key.0.clone();
        if !self.preview_pages.places.remember(&identity, &route) {
            return;
        }
        let saving = self.runtime.preview_keep_place(self.path.clone(), identity, route);
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            Some(copy::JOB_KEEPING_PREVIEW_PLACE.as_str()),
            JobTracking::routine(),
            saving,
            cx,
            |view, outcome, cx| {
                if let Err(error) = outcome {
                    view.report_operation_error(copy::PREVIEW_PLACE_SAVE_FAILED, &error, cx);
                }
            },
        );
    }

    fn restore_place(&self, side: PreviewSide) {
        let Some(page) = self.preview_pages.side(side).filter(|page| page.loaded) else {
            return;
        };
        let place = self.preview_pages.places.place(&page.key.0);
        if let (Some(view), Some(place)) = (&page.view, place)
            && view.route().as_deref() != Some(place)
        {
            view.open_route(place);
        }
    }

    fn load_preview_routes(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let selected = self.reviewed_files().and_then(|reviewed| reviewed.selected_path(side));
        let Some(page) = self.preview_pages.side_mut(side).as_mut() else {
            return;
        };
        let Some(path) = selected.filter(|_| page.view.is_some()) else {
            page.routes = None;
            return;
        };
        if page.routes.as_ref().is_some_and(|(asked, _)| *asked == path) {
            return;
        }
        page.routes = Some((path.clone(), PreviewFileRoutes::default()));
        let key = page.key.clone();
        let prefix = page.components.source_prefix().to_owned();
        let revision = key.0.revision.clone();
        let cancel = Arc::clone(&page.indexing);
        let loading = self.runtime.preview_file_routes(
            self.path.clone(),
            revision,
            prefix,
            path.clone(),
            Arc::clone(&cancel),
        );
        let canceller: JobCanceller = Rc::new(move |_, _| cancel.store(true, Ordering::Release));
        spawn_tracked_with(
            self.jobs.clone(),
            self.messages.clone(),
            Some(copy::JOB_FINDING_PREVIEW_PAGES.as_str()),
            JobTracking { canceller: Some(canceller), ..JobTracking::finished() },
            loading,
            cx,
            move |view, outcome, cx| {
                let Some(page) = view.preview_pages.current(side, &key) else {
                    return;
                };
                let Some((asked, routes)) =
                    page.routes.as_mut().filter(|(asked, _)| *asked == path)
                else {
                    return;
                };
                match outcome {
                    Ok(found) => *routes = found,
                    Err(error) if is_cancelled(&error) => {
                        asked.clear();
                        page.indexing = Arc::default();
                    }
                    Err(error) => {
                        view.report_operation_error(copy::PREVIEW_ROUTES_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn pair_identities(&self) -> Option<[PreviewIdentity; 2]> {
        let (head, base) = (&self.preview, &self.comparison.base);
        let pair = [head.pairable_identity()?.clone(), base.pairable_identity()?.clone()];
        head.startable_identity().or(base.startable_identity())?;
        Some(pair)
    }

    pub fn begin_pair_start(&mut self) -> Option<[PreviewIdentity; 2]> {
        let pair = self.pair_identities()?;
        self.preview.begin_pair_start();
        self.comparison.base.begin_pair_start();
        Some(pair)
    }

    pub fn close_preview(&mut self, side: PreviewSide) {
        match side {
            PreviewSide::Head => {
                self.preview.close();
                self.comparison.close();
            }
            PreviewSide::Base => self.comparison.base.close(),
        }
    }

    pub fn take_abandoned_previews(&mut self) -> Vec<(PreviewIdentity, u64)> {
        let mut abandoned = self.preview.take_abandoned();
        abandoned.extend(self.comparison.base.take_abandoned());
        abandoned
    }

    pub(super) fn preview_action(
        &mut self,
        side: PreviewSide,
        action: PreviewAction,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let run = PreviewRun { side, stopping: action == PreviewAction::Stop };
        let model = self.preview_side_mut(side);
        match action {
            PreviewAction::AskInstallRuntime => self.install_confirm = !self.preview.installing,
            PreviewAction::CancelInstallRuntime => self.install_confirm = false,
            PreviewAction::InstallRuntime => self.install_runtime(cx),
            PreviewAction::Inspect => {
                self.preview_modal_open = true;
                self.modal.open();
            }
            PreviewAction::Dismiss => {
                self.preview_modal_open = false;
            }
            PreviewAction::Open(number) => match model.begin_open(number) {
                Ok(target) => self.finish_preview(
                    run,
                    copy::JOB_OPENING_PREVIEW.as_str(),
                    copy::PREVIEW_OPEN_FAILED.as_str(),
                    runtime.preview_open(path, target),
                    PreviewModel::apply_open,
                    cx,
                ),
                Err(summary) => self.refuse(summary, cx),
            },
            PreviewAction::Approve(approval) => {
                if let Some((identity, digest)) = model.begin_approve(approval) {
                    let (job, failure) = match approval {
                        PreviewApproval::Configuration => (
                            copy::JOB_APPROVING_PREVIEW.as_str(),
                            copy::PREVIEW_APPROVE_FAILED.as_str(),
                        ),
                        PreviewApproval::Hosts => (
                            copy::JOB_ALLOWING_PREVIEW_HOSTS.as_str(),
                            copy::PREVIEW_ALLOW_HOSTS_FAILED.as_str(),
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
            PreviewAction::FetchImages => {
                if let Some((identity, shown)) = model.begin_images() {
                    let fetched = runtime.preview_fetch_images(path, identity.clone(), shown);
                    let job = copy::JOB_DOWNLOADING_PREVIEW_IMAGES;
                    self.spawn_tracked(job.as_str(), fetched, cx, move |view, outcome, cx| {
                        let (images, failure) = match outcome {
                            Ok(fetched) => fetched,
                            Err(error) => (None, Some(error)),
                        };
                        view.preview_side_mut(run.side).apply_images(&identity, images);
                        if let Some(error) = failure {
                            let summary = copy::PREVIEW_IMAGES_FAILED;
                            view.report_operation_error(summary, &error, cx);
                        }
                        view.settle_preview(run.side, cx);
                        cx.notify();
                    });
                }
            }
            PreviewAction::Export => {
                if let Some(proposal) = model.begin_export() {
                    let exported = runtime.preview_export(path, proposal);
                    self.finish_preview(
                        run,
                        copy::JOB_EXPORTING_PREVIEW.as_str(),
                        copy::PREVIEW_EXPORT_FAILED.as_str(),
                        async move { preview_export_result(exported.await?) },
                        PreviewModel::apply_export,
                        cx,
                    );
                }
            }
            PreviewAction::Configure => {
                if model.begin_configure() {
                    self.modal.open();
                    self.finish_preview(
                        run,
                        copy::JOB_READING_PREVIEW_CONFIGURATION.as_str(),
                        copy::PREVIEW_CONFIGURE_READ_FAILED.as_str(),
                        runtime.preview_configuration_has_comments(path),
                        PreviewModel::apply_form,
                        cx,
                    );
                }
            }
            PreviewAction::Setup(step) => self.preview_setup_step(side, step, cx),
            PreviewAction::Edit(field, text) => model.edit_form(field, text),
            PreviewAction::CancelEdit => model.cancel_form(),
            PreviewAction::Save => match model.begin_save() {
                Some(Ok((identity, edit))) => self.finish_preview(
                    run,
                    copy::JOB_CONFIGURING_PREVIEW.as_str(),
                    copy::PREVIEW_CONFIGURE_FAILED.as_str(),
                    runtime.preview_edit(path, identity, edit),
                    PreviewModel::apply_open,
                    cx,
                ),
                Some(Err(rejection)) => self.refuse(preview_rejection_line(rejection), cx),
                None => {}
            },
            PreviewAction::Start => {
                if let Some(identity) = model.begin_start() {
                    let starting = runtime.preview_start(path, identity);
                    self.finish_preview(
                        run,
                        copy::JOB_STARTING_PREVIEW.as_str(),
                        copy::PREVIEW_START_FAILED.as_str(),
                        stop_if_left(cx.weak_entity(), runtime, starting, |launch| {
                            launch.owned_session().into_iter().collect()
                        }),
                        PreviewModel::apply_launch,
                        cx,
                    );
                }
            }
            PreviewAction::UseCheckoutFile => {
                if let Some(identity) = model.begin_use_checkout() {
                    self.finish_preview(
                        run,
                        copy::JOB_CONFIGURING_PREVIEW.as_str(),
                        copy::PREVIEW_CONFIGURE_FAILED.as_str(),
                        runtime.preview_use_checkout(path, identity),
                        PreviewModel::apply_open,
                        cx,
                    );
                }
            }
            PreviewAction::OpenBrowser => self.open_preview_in_browser(side, cx),
            PreviewAction::Stop => {
                if let Some((identity, generation)) = model.begin_stop() {
                    self.finish_preview(
                        run,
                        copy::JOB_STOPPING_PREVIEW.as_str(),
                        copy::PREVIEW_STOP_FAILED.as_str(),
                        runtime.preview_stop(path, identity, generation),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Refresh => {
                if let Some(identity) = model.begin_refresh() {
                    self.preview_pages.side_mut(side).take_if(|page| page.view.is_none());
                    cx.emit(PreviewPreflightRefreshed);
                    let target = PreviewTarget {
                        pull_request_id: identity.pull_request_id,
                        revision: identity.revision,
                    };
                    self.finish_preview(
                        run,
                        copy::JOB_REFRESHING_PREVIEW.as_str(),
                        copy::PREVIEW_REFRESH_FAILED.as_str(),
                        runtime.preview_open(path, target),
                        PreviewModel::apply_open,
                        cx,
                    );
                }
            }
            PreviewAction::Close => {
                self.keep_place(self.preview_pages.shown, cx);
                self.close_preview(side);
                self.settle_preview(PreviewSide::Base, cx);
            }
            PreviewAction::Show => {
                self.keep_place(self.preview_pages.shown, cx);
                self.preview_pages.shown = side;
                self.restore_place(side);
                self.reveal_preview_file(side);
                self.load_preview_routes(side, cx);
            }
            PreviewAction::Viewport(viewport) => self.preview_pages.viewport = viewport,
            PreviewAction::OpenRoute(route) => {
                if let Some(view) =
                    self.preview_pages.side(side).and_then(|page| page.view.as_ref())
                {
                    view.open_route(&route);
                }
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
                let page = self.preview_pages.side_mut(side);
                if page.as_ref().is_some_and(|page| reopens_preview_page(navigation, page.halted)) {
                    *page = None;
                } else if let Some(view) = page.as_ref().and_then(|page| page.view.as_ref()) {
                    view.navigate(navigation);
                }
            }
        }
        self.settle_preview(side, cx);
        cx.notify();
    }

    fn open_preview_in_browser(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let Some((identity, generation)) = self.preview_side(side).live_page() else {
            return;
        };
        self.spawn_tracked(
            copy::JOB_OPENING_PREVIEW_PAGE.as_str(),
            self.runtime.preview_page_address(identity, generation),
            cx,
            |view, address, cx| {
                let url = address.map(|address| address.map(|(url, _)| url));
                open_external(url, copy::PREVIEW_LINK_FAILED.as_str(), &view.messages, None, cx);
            },
        );
    }

    fn set_installing(&mut self, installing: bool) {
        for side in PREVIEW_SIDES {
            self.preview_side_mut(side).installing = installing;
        }
    }

    fn install_runtime(&mut self, cx: &mut Context<Self>) {
        self.install_confirm = false;
        self.set_installing(true);
        let installing = self.runtime.preview_guest_install();
        self.spawn_tracked(
            copy::REVIEW_PREVIEW_RUNTIME_INSTALLING.as_str(),
            installing,
            cx,
            |view, outcome, cx| {
                view.set_installing(false);
                cx.emit(PreviewPreflightRefreshed);
                cx.notify();
                match outcome {
                    Ok(()) => {
                        for side in PREVIEW_SIDES {
                            view.preview_action(side, PreviewAction::Refresh, cx);
                        }
                    }
                    Err(error) => {
                        view.report_operation_error(copy::REVIEW_PREVIEW_INSTALL_FAILED, &error, cx)
                    }
                }
            },
        );
    }

    pub fn preview_modal(&self, on_action: &RepositoryPullRequestsHandler) -> Option<AnyElement> {
        if !self.preview_modal_open
            || self.install_confirm
            || PREVIEW_SIDES.into_iter().any(|side| self.preview_side(side).form().is_some())
        {
            return None;
        }
        let preview = self.preview_panel();
        let comparison =
            preview.as_ref().and_then(|preview| self.comparison_view_for(preview.number));
        Some(crate::organisms::pull_request_preview_modal(
            preview.as_ref(),
            comparison.as_ref(),
            &self.modal.focus,
            on_action,
        ))
    }

    pub fn preview_form(&self, on_action: &RepositoryPullRequestsHandler) -> Option<AnyElement> {
        if self.install_confirm {
            let answer = |action| {
                let action = RepositoryPullRequestsAction::Preview(PreviewSide::Head, action);
                Box::new(action_click(on_action, action))
            };
            return Some(
                modal_around(discard_confirmation(
                    REVIEW_PREVIEW_INSTALL_CONFIRMATION,
                    copy::REVIEW_PREVIEW_INSTALL.as_str(),
                    copy::REVIEW_PREVIEW_INSTALL_SUBJECT.as_str(),
                    copy::REVIEW_PREVIEW_INSTALL_WARNING.as_str(),
                    copy::REVIEW_PREVIEW_INSTALL.as_str(),
                    answer(PreviewAction::InstallRuntime),
                    answer(PreviewAction::CancelInstallRuntime),
                ))
                .show(),
            );
        }
        PREVIEW_SIDES.into_iter().find_map(|side| {
            let model = self.preview_side(side);
            let form = model.form()?;
            let focus = &self.modal.focus;
            Some(match model.setup() {
                Some(setup) => preview_setup_dialog(setup, model.is_busy(), side, focus, on_action),
                None => preview_configuration_dialog(form, side, focus, on_action),
            })
        })
    }

    fn reviewed_files(&self) -> Option<&ReviewedFiles> {
        let head = self.preview_side(PreviewSide::Head);
        self.preview_pages.reviewed.as_ref().filter(|reviewed| head.is_current(reviewed.sequence))
    }

    fn reveal_preview_file(&mut self, side: PreviewSide) {
        let selected = self.reviewed_files().and_then(|reviewed| reviewed.selected_path(side));
        if let (Some(path), Some(page)) = (selected, self.preview_pages.side_mut(side).as_mut()) {
            let instance = page.components.reveal(&path);
            page.focus(instance);
        }
    }

    pub(super) fn stop_previews_on_release(cx: &mut Context<Self>) {
        let host = cx.entity_id();
        cx.on_release(move |view, cx| {
            view.close_preview(PreviewSide::Head);
            view.stop_abandoned_previews(cx);
            for side in PREVIEW_SIDES {
                for group in PREVIEW_LINE_GROUPS {
                    let group = view.preview_line_group(group, side, host);
                    dismiss_group(&view.messages, &group, cx);
                }
            }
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
        for (identity, generation) in self.take_abandoned_previews() {
            let closing = self.runtime.preview_close(identity, generation);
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
        let model = self.preview_side_mut(side);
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
        let model = self.preview_side_mut(side);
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
        if self.preview_pages.shown == side {
            self.keep_place(side, cx);
        }
        let model = self.preview_side_mut(side);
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
        let live = self.preview_side(side).live_page();
        let page = self.preview_pages.side_mut(side);
        if page.as_ref().map(|page| &page.key) == live.as_ref() {
            return;
        }
        *page = live.clone().map(|key| PreviewPage {
            key,
            view: None,
            components: PreviewComponents::new(String::new()),
            loaded: false,
            routes: None,
            indexing: Arc::default(),
            halted: false,
            documented: false,
            started: false,
        });
        self.sync_preview_line(element_ids::PREVIEW_COMPONENTS_GROUP, side, None, cx);
        let Some(key) = live else {
            return;
        };
        let kept = self.runtime.preview_kept_place(key.0.clone());
        let opening = self.runtime.preview_page_address(key.0.clone(), key.1);
        self.spawn_tracked(
            copy::JOB_OPENING_PREVIEW_PAGE.as_str(),
            async move { Ok::<_, shared_errors::Error>((kept.await, opening.await?)) },
            cx,
            move |view, outcome, cx| {
                let address = outcome.map(|(kept, address)| {
                    match kept {
                        Ok(place) => view.preview_pages.places.load(&key.0, place),
                        Err(error) => {
                            view.report_operation_error(copy::PREVIEW_PLACE_UNREADABLE, &error, cx);
                        }
                    }
                    address
                });
                view.show_preview_page(side, key, address, cx)
            },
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
        self.load_preview_routes(side, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(event) = events.next().await {
                let Some(view) = this.upgrade() else {
                    return;
                };
                if event == WebViewEvent::Link {
                    let link = events.take_link();
                    view.update(cx, |view, cx| view.follow_preview_link(link, cx));
                    continue;
                }
                if event != WebViewEvent::Document {
                    let failure = match event {
                        WebViewEvent::Crashed | WebViewEvent::Unavailable(_) => {
                            events.take_failure()
                        }
                        _ => None,
                    };
                    let details = failure.iter().flat_map(|text| text.lines()).map(str::to_owned);
                    let details = details.collect();
                    view.update(cx, |view, cx| {
                        view.preview_page_event(side, &key, event, details, cx);
                    });
                    continue;
                }
                let document = events.take_document();
                let number = document.number;
                let reading =
                    view.update(cx, |view, cx| view.read_preview_page(side, &key, document, cx));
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

    fn follow_preview_link(&mut self, link: Option<String>, cx: &mut Context<Self>) {
        if let Some(link) = link {
            let messages = self.messages.clone();
            open_external(Ok(Some(link)), copy::PREVIEW_LINK_FAILED.as_str(), &messages, None, cx);
        }
    }

    fn preview_page_loaded(&mut self, side: PreviewSide, key: &PageKey, cx: &mut Context<Self>) {
        let Some(page) = self.preview_pages.current(side, key) else {
            return;
        };
        if !std::mem::replace(&mut page.loaded, true) {
            self.restore_place(side);
        } else if self.preview_pages.shown == side {
            self.keep_place(side, cx);
        }
    }

    fn read_preview_page(
        &mut self,
        side: PreviewSide,
        key: &PageKey,
        document: WebViewDocument,
        cx: &mut Context<Self>,
    ) -> Option<RuntimeFuture<PreviewAdapterSnapshot>> {
        let page = self.preview_pages.current(side, key)?;
        page.documented = true;
        let components = &mut page.components;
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
            let failure =
                Some((copy::PREVIEW_COMPONENTS_FAILED.as_str(), vec![error.to_string()], None));
            self.sync_preview_line(element_ids::PREVIEW_COMPONENTS_GROUP, side, failure, cx);
        }
        self.publish_preview_page(side, key, cx);
        if self.preview_pages.shown == side {
            self.reveal_preview_file(side);
        }
        cx.notify();
    }

    fn publish_preview_page(&mut self, side: PreviewSide, key: &PageKey, cx: &mut Context<Self>) {
        let Some(changed) = self.reviewed_files().map(|reviewed| reviewed.changed(side)) else {
            return;
        };
        let Some(snapshot) =
            self.preview_pages.current(side, key).and_then(|page| page.components.begin_publish())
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
                        view.report_operation_error(copy::PREVIEW_MAPPING_FAILED, &error, cx);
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
        details: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if event == WebViewEvent::Finished {
            return self.preview_page_loaded(side, key, cx);
        }
        let Some(page) = self.preview_pages.current(side, key) else {
            return;
        };
        let event = match event {
            WebViewEvent::Crashed if !page.started => {
                WebViewEvent::Unavailable(WebViewUnavailable::Missing)
            }
            event => event,
        };
        page.halted |= halts_preview_page(event, page.documented);
        let line: Option<(&'static str, Option<ToastAction>)> = match event {
            WebViewEvent::Started => {
                page.started = true;
                page.halted = false;
                None
            }
            WebViewEvent::Finished | WebViewEvent::Document | WebViewEvent::Link => return,
            WebViewEvent::Failed => Some((copy::PREVIEW_PAGE_FAILED.as_str(), None)),
            WebViewEvent::Refused | WebViewEvent::Left => {
                Some((copy::PREVIEW_PAGE_REFUSED.as_str(), None))
            }
            WebViewEvent::Crashed => Some((copy::PREVIEW_PAGE_CRASHED.as_str(), None)),
            WebViewEvent::Unavailable(reason) => {
                let before_anything_ran = !page.started;
                page.view = None;
                cx.notify();
                let opens_browser = before_anything_ran
                    && matches!(reason, WebViewUnavailable::Missing | WebViewUnavailable::Sandbox);
                let line = match (reason, opens_browser) {
                    (WebViewUnavailable::Platform, _) => copy::PREVIEW_PAGE_UNSUPPORTED.as_str(),
                    (WebViewUnavailable::Outdated, _) => copy::PREVIEW_PAGE_OUTDATED.as_str(),
                    (WebViewUnavailable::Policy, _) => copy::PREVIEW_PAGE_UNRESTRICTED.as_str(),
                    (WebViewUnavailable::Missing, true) => {
                        copy::PREVIEW_PAGE_BUILTIN_MISSING_OPENED_BROWSER.as_str()
                    }
                    (WebViewUnavailable::Missing, false) => {
                        copy::PREVIEW_PAGE_BUILTIN_MISSING.as_str()
                    }
                    (WebViewUnavailable::Sandbox, true) => {
                        copy::PREVIEW_PAGE_SANDBOX_REFUSED_OPENED_BROWSER.as_str()
                    }
                    (WebViewUnavailable::Sandbox, false) => {
                        copy::PREVIEW_PAGE_SANDBOX_REFUSED.as_str()
                    }
                };
                if opens_browser {
                    self.open_preview_in_browser(side, cx);
                    Some((line, None))
                } else {
                    let view = cx.entity().downgrade();
                    let action = ToastAction::new(copy::CI_OPEN_IN_BROWSER, move |_, cx| {
                        let _ = view.update(cx, |view, cx| view.open_preview_in_browser(side, cx));
                    });
                    Some((line, Some(action)))
                }
            }
        };
        let line = line.map(|(line, action)| (line, details, action));
        self.sync_preview_line(element_ids::PREVIEW_PAGE_GROUP, side, line, cx);
    }

    pub(super) fn refuse(&mut self, summary: impl Into<Caption>, cx: &mut Context<Self>) {
        let summary: Caption = summary.into();
        push_note(&self.messages, summary, None, cx);
    }

    pub(super) fn comparison_action(&mut self, action: ComparisonAction, cx: &mut Context<Self>) {
        match action {
            ComparisonAction::Pin(number) => self.pin_comparison(number, cx),
            ComparisonAction::Start => self.start_preview_pair(cx),
            ComparisonAction::CopyConfiguration => self.copy_preview_configuration(cx),
            ComparisonAction::Close => self.close_comparison(cx),
        }
        cx.notify();
    }

    fn close_comparison(&mut self, cx: &mut Context<Self>) {
        self.comparison.close();
        self.settle_preview(PreviewSide::Base, cx);
    }

    fn copy_preview_configuration(&mut self, cx: &mut Context<Self>) {
        let Some([source, target]) = self.configuration_copy() else {
            return;
        };
        self.comparison.base.begin_copy();
        let copying = self.runtime.preview_copy_configuration(self.path.clone(), source, target);
        let run = PreviewRun { side: PreviewSide::Base, stopping: false };
        self.finish_preview(
            run,
            copy::JOB_COPYING_PREVIEW_CONFIGURATION.as_str(),
            copy::PREVIEW_COPY_CONFIGURATION_FAILED,
            copying,
            PreviewModel::apply_open,
            cx,
        );
    }

    fn start_preview_pair(&mut self, cx: &mut Context<Self>) {
        let Some(identities) = self.begin_pair_start() else {
            return;
        };
        let sequences = PREVIEW_SIDES.map(|side| (side, self.preview_side(side).sequence()));
        let starting = self.runtime.preview_start_pair(self.path.clone(), identities);
        let starting =
            stop_if_left(cx.weak_entity(), self.runtime.clone(), starting, |pair| match pair {
                PreviewPairStart::Started(launches) => {
                    launches.iter().filter_map(|launch| launch.owned_session()).collect()
                }
                PreviewPairStart::Refused(_) => Vec::new(),
            });
        self.settle_previews(cx);
        self.spawn_tracked(
            copy::JOB_STARTING_PREVIEW_PAIR.as_str(),
            starting,
            cx,
            move |view, outcome, cx| {
                let model = &mut *view;
                let refusal = match outcome {
                    Ok(PreviewPairStart::Started(sessions)) => {
                        for ((side, sequence), session) in sequences.into_iter().zip(sessions) {
                            model.preview_side_mut(side).apply_launch(sequence, session);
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
            .preview_side(PreviewSide::Head)
            .target(number)
            .cloned()
            .ok_or(copy::REVIEW_PREVIEW_TARGET_MISSING.as_str())
            .and_then(|head| self.comparison.begin_pair(number, &head));
        match pinned {
            Ok((base, head, sequence)) => {
                let loading = self.runtime.commit_files(self.path.clone(), head, vec![base]);
                self.spawn_tracked(
                    copy::JOB_LOADING_PREVIEW_COMPARISON.as_str(),
                    loading,
                    cx,
                    move |view, outcome, cx| {
                        let comparison = &mut view.comparison;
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
        let model = self.preview_side(side);
        let line =
            model.unavailable_message().map(|line| (line, model.unavailable_details(), None));
        self.sync_preview_line(element_ids::PREVIEW_UNAVAILABLE_GROUP, side, line, cx);
    }

    fn preview_line_group(&self, group: &str, side: PreviewSide, host: EntityId) -> String {
        format!("{group}:{host:?}:{}:{side:?}", self.path.display())
    }

    fn sync_preview_line(
        &mut self,
        group: &str,
        side: PreviewSide,
        line: Option<(&'static str, Vec<String>, Option<ToastAction>)>,
        cx: &mut Context<Self>,
    ) {
        let group = self.preview_line_group(group, side, cx.entity_id());
        self.messages.update(cx, |messages, cx| match line {
            Some((line, details, action)) => {
                let code = std::iter::once(line)
                    .chain(details.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                messages.dismiss_group_except(&group, &[&code], cx);
                let key =
                    MessageKey { group, kind: MessageKind::PreviewUnavailable, code: Some(code) };
                let severity = MessageSeverity::Error;
                let text = (line, details.as_slice());
                messages.push_keyed_lines_in(key, severity, None, text, action, cx);
            }
            None => messages.dismiss_group(&group, cx),
        });
    }

    fn preview_setup_step(
        &mut self,
        side: PreviewSide,
        step: PreviewSetupAction,
        cx: &mut Context<Self>,
    ) {
        let model = self.preview_side_mut(side);
        let change = match step {
            PreviewSetupAction::Open => {
                if let Some(identity) = model.begin_setup() {
                    let read = self.runtime.preview_setup(self.path.clone(), identity);
                    self.finish_preview_setup(side, read, cx);
                }
                return cx.notify();
            }
            PreviewSetupAction::Menu(menu) => {
                model.open_setup_menu(menu);
                return cx.notify();
            }
            PreviewSetupAction::TypeValue(name, value) => {
                model.type_setup_value(name, value);
                return cx.notify();
            }
            PreviewSetupAction::Close => return self.close_preview_setup(side, cx),
            PreviewSetupAction::TakeFile => return self.take_preview_values(side, cx),
            PreviewSetupAction::ChooseCompose(file) => {
                PreviewSetupChange { compose_file: Some(file), ..PreviewSetupChange::default() }
            }
            PreviewSetupAction::ChooseDockerfile(image, dockerfile) => PreviewSetupChange {
                dockerfiles: vec![(image, dockerfile)],
                ..PreviewSetupChange::default()
            },
            PreviewSetupAction::ChooseStartScript(script) => {
                PreviewSetupChange { start_script: Some(script), ..PreviewSetupChange::default() }
            }
            PreviewSetupAction::CreateValues => PreviewSetupChange {
                create_values: true,
                release: true,
                ..PreviewSetupChange::default()
            },
            PreviewSetupAction::Save => PreviewSetupChange {
                typed_values: model
                    .setup()
                    .into_iter()
                    .flat_map(|form| form.typed.clone())
                    .collect(),
                release: true,
                ..PreviewSetupChange::default()
            },
        };
        let close = change.release && !change.create_values;
        self.save_preview_setup(side, change, close, cx);
    }

    fn save_preview_setup(
        &mut self,
        side: PreviewSide,
        change: PreviewSetupChange,
        close: bool,
        cx: &mut Context<Self>,
    ) {
        let model = self.preview_side_mut(side);
        if let Some(identity) = model.begin_setup_change(close) {
            let saved = self.runtime.preview_save_setup(self.path.clone(), identity, change);
            self.finish_preview_setup(side, saved, cx);
        }
        cx.notify();
    }

    fn finish_preview_setup(
        &mut self,
        side: PreviewSide,
        request: impl Future<Output = Result<PreviewSetup>> + 'static,
        cx: &mut Context<Self>,
    ) {
        let sequence = self.preview_side(side).sequence();
        self.spawn_tracked(
            copy::JOB_CONFIGURING_PREVIEW.as_str(),
            request,
            cx,
            move |view, outcome, cx| {
                let model = view.preview_side_mut(side);
                match outcome {
                    Ok(setup) => {
                        model.apply_setup(sequence, setup);
                        if model.setup().is_some_and(|form| form.close_when_saved) {
                            view.close_preview_setup(side, cx);
                        }
                    }
                    Err(error) => {
                        model.fail(sequence);
                        view.report_operation_error(copy::PREVIEW_SETUP_FAILED, &error, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn take_preview_values(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let prompt = file_options(copy::PREVIEW_SETUP_FILE_PROMPT, false);
        let picked = cx.prompt_for_paths(prompt);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let path = picked_paths(picked, &messages, cx).await.into_iter().next();
            let (Some(path), Some(view)) = (path, this.upgrade()) else { return };
            view.update(cx, |view, cx| {
                let change = PreviewSetupChange {
                    values_file: Some(path),
                    release: true,
                    ..PreviewSetupChange::default()
                };
                view.save_preview_setup(side, change, false, cx);
            });
        })
        .detach();
    }

    fn close_preview_setup(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let model = self.preview_side_mut(side);
        let number = model.number();
        if model.close_setup() {
            model.cancel_form();
            if let Some(number) = number {
                self.preview_action(side, PreviewAction::Open(number), cx);
            }
        }
        cx.notify();
    }

    fn finish_preview<T: 'static>(
        &mut self,
        run: PreviewRun,
        job: &'static str,
        failure: impl Into<Caption>,
        request: impl Future<Output = Result<T>> + 'static,
        apply: fn(&mut PreviewModel, u64, T),
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        let sequence = self.preview_side(run.side).sequence();
        self.spawn_tracked(job, request, cx, move |view, outcome, cx| {
            let model = view.preview_side_mut(run.side);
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

pub(crate) struct PullRequestPreviewHost {
    runtime: RepositoryRuntime,
    path: std::path::PathBuf,
    messages: gpui::Entity<crate::messages::MessageCentre>,
    jobs: gpui::Entity<crate::jobs::BackgroundJobs>,
    preview: PreviewModel,
    comparison: PreviewComparison,
    selected: Option<u64>,
    preview_pages: PreviewPages,
    modal: super::repository::modal_focus::ModalFocus,
    preview_modal_open: bool,
    install_confirm: bool,
}

pub(crate) struct PreviewPreflightRefreshed;

impl gpui::EventEmitter<PreviewPreflightRefreshed> for PullRequestPreviewHost {}

crate::jobs::tracked_view!(PullRequestPreviewHost);

impl PullRequestPreviewHost {
    pub(crate) fn sync_inputs(
        &mut self,
        inputs: Option<crate::model::PreviewInputs>,
        selected: Option<u64>,
    ) {
        match inputs {
            Some((targets, bases)) => {
                self.preview.set_targets(targets);
                self.comparison.set_bases(bases);
            }
            None => self.close_preview(PreviewSide::Head),
        }
        self.selected = selected;
    }

    pub(crate) fn request(&mut self, number: u64) {
        self.preview.request(number);
    }
    pub(crate) fn take_requested(&mut self) -> Option<u64> {
        self.preview.take_requested()
    }
    pub(crate) fn cancel_request(&mut self) {
        self.preview.cancel_request();
    }

    pub(crate) fn is_modal_open(&self) -> bool {
        self.preview_modal_open
            || self.install_confirm
            || PREVIEW_SIDES.into_iter().any(|side| self.preview_side(side).form().is_some())
    }

    pub(crate) fn take_focus(
        &mut self,
        window: &mut gpui::Window,
        return_focus: &gpui::FocusHandle,
        cx: &mut App,
    ) {
        if !self.is_modal_open() && self.modal.focus.contains_focused(window, cx) {
            window.focus(return_focus, cx);
        }
        self.modal.take_focus(window, cx);
    }

    pub(crate) fn new(
        runtime: RepositoryRuntime,
        path: std::path::PathBuf,
        inputs: crate::model::PreviewInputs,
        selected: Option<u64>,
        messages: gpui::Entity<crate::messages::MessageCentre>,
        jobs: gpui::Entity<crate::jobs::BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::stop_previews_on_release(cx);
        let mut preview = PreviewModel::default();
        preview.set_targets(inputs.0);
        let mut comparison = PreviewComparison::default();
        comparison.set_bases(inputs.1);
        Self {
            runtime,
            path,
            messages,
            jobs,
            preview,
            comparison,
            selected,
            preview_pages: PreviewPages::default(),
            modal: super::repository::modal_focus::ModalFocus::new(cx),
            preview_modal_open: false,
            install_confirm: false,
        }
    }

    pub(crate) fn panels(
        &self,
        selected: Option<u64>,
    ) -> (Option<crate::model::PreviewPanelView>, Option<crate::model::ComparisonView>) {
        (self.preview.panel(selected), selected.and_then(|number| self.comparison_view_for(number)))
    }

    pub(crate) fn handler(entity: &gpui::Entity<Self>) -> RepositoryPullRequestsHandler {
        let entity = entity.clone();
        Rc::new(move |action, cx| {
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
        summary: impl Into<Caption>,
        error: &shared_errors::Error,
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
        push_failure(&self.messages, summary, error, cx);
    }
}

impl PullRequestPreviewHost {
    pub fn preview_dock(&self, number: u64) -> Option<PreviewDock> {
        let model = self;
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
        let routes = shown
            .and_then(|page| page.routes.as_ref())
            .map_or_else(Default::default, |(_, routes)| routes.clone());
        let viewport = self.preview_pages.viewport;
        Some(PreviewDock { side, panel, compared, comparison, page, file, routes, viewport })
    }

    pub(crate) fn shows(&self, number: u64) -> bool {
        self.preview_side(PreviewSide::Head).shows(number)
    }

    pub fn previews(&self, number: u64) -> bool {
        self.preview_side(PreviewSide::Head).previews(number)
    }

    pub fn needs_reviewed_files(&self, number: u64) -> bool {
        self.previews(number) && self.reviewed_files().is_none()
    }

    pub fn set_reviewed_files(
        &mut self,
        files: Vec<PreviewFile>,
        selected: Option<PreviewFile>,
        cx: &mut Context<Self>,
    ) {
        let sequence = self.preview_side(PreviewSide::Head).sequence();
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
        for side in PREVIEW_SIDES {
            self.load_preview_routes(side, cx);
        }
        cx.notify();
    }

    pub fn leave_preview(&mut self, number: u64, cx: &mut Context<Self>) {
        let previewed = |side: PreviewSide| self.preview_side(side).previews(number);
        if PREVIEW_SIDES.into_iter().any(previewed) {
            self.preview_modal_open = false;
            self.preview_action(PreviewSide::Head, PreviewAction::Close, cx);
        }
    }
}

impl RepositoryView {
    pub(super) fn preview_action(
        &mut self,
        side: PreviewSide,
        action: PreviewAction,
        cx: &mut Context<Self>,
    ) {
        self.preview_host.update(cx, |host, cx| {
            host.sync_inputs(
                self.repository_pull_requests.preview_inputs(),
                self.repository_pull_requests.selected_row().map(|row| row.number),
            );
            host.preview_action(side, action, cx);
        });
    }

    pub(super) fn comparison_action(&mut self, action: ComparisonAction, cx: &mut Context<Self>) {
        self.preview_host.update(cx, |host, cx| host.comparison_action(action, cx));
    }

    pub(super) fn settle_previews(&mut self, cx: &mut Context<Self>) {
        self.preview_host.update(cx, |host, cx| {
            host.sync_inputs(
                self.repository_pull_requests.preview_inputs(),
                self.repository_pull_requests.selected_row().map(|row| row.number),
            );
            host.settle_previews(cx);
            cx.notify();
        });
    }
}
