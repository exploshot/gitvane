use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollHandle, SharedString,
    WeakEntity, Window, div, px, rgb,
};
use shared_errors::{Error, Result};
use shared_types::{
    DiffFile, DiffFileSummary, GraphPage, ImageBlobRead, RepositoryUnavailableReason,
};
use workspace_runtime::repository_watch::RepositoryWatchEvent;

use crate::atoms::{
    action_button, edited_query, muted_text, scrolled_rows, search_field, split_handle,
};
use crate::copy;
use crate::element_ids::{
    GRAPH_SEARCH_ID, OPERATION_BANNER_SELECTOR, REPOSITORY_BACK_ID, REPOSITORY_FAILED_SELECTOR,
    REPOSITORY_LOADING_SELECTOR, REPOSITORY_UNAVAILABLE_SELECTOR, REPOSITORY_VIEW_SELECTOR,
    SIDEBAR_FILTER_ID, SIDEBAR_FILTER_SELECTOR, SLOT_STATUS_SELECTOR, SPLIT_HANDLE_ID,
};
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, deliver_from_task};
use crate::model::{
    CommitHeader, DetailEffect, DetailModel, DiffEffect, DiffLayout, DiffModel, FileLocation,
    GraphModel, LoadGate, PageEffect, RepositoryData, sidebar_sections, unavailable_line,
    unavailable_reason,
};
use crate::molecules::empty_state;
use crate::organisms::{
    CommitAction, CommitDetail, CommitGraph, DiffViewer, FileAction, LayoutAction, SelectRef,
    commit_detail, commit_graph, diff_viewer, repository_sidebar,
};
use crate::runtime::{RepositoryRuntime, RepositoryWatch, RuntimeFuture, WatchMessage, WatchStop};
use crate::theme;

enum RepositoryState {
    Loading,
    Ready(RepositoryData),
    Unavailable(RepositoryUnavailableReason),
    Failed,
}

pub enum RepositoryEvent {
    Closed,
}

pub struct RepositoryView {
    runtime: RepositoryRuntime,
    path: PathBuf,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    state: RepositoryState,
    loads: LoadGate,
    filter: String,
    filter_focus: FocusHandle,
    selected: Option<String>,
    graph: GraphModel,
    graph_scroll: ScrollHandle,
    graph_query: String,
    graph_focus: FocusHandle,
    graph_selected: Option<String>,
    graph_menu: Option<String>,
    diff: DiffModel,
    diff_scroll: ScrollHandle,
    detail: DetailModel,
    detail_scroll: ScrollHandle,
    sidebar_width: f32,
    drag: Option<(f32, f32)>,
    stop: WatchStop,
}

impl EventEmitter<RepositoryEvent> for RepositoryView {}

impl Drop for RepositoryView {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl RepositoryView {
    pub fn new(
        runtime: RepositoryRuntime,
        path: PathBuf,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (stop, watching) = runtime.watch(path.clone());
        let followed = messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            follow(&this, &followed, watching, cx).await;
        })
        .detach();
        let mut view = Self {
            runtime,
            path,
            messages,
            jobs,
            state: RepositoryState::Loading,
            loads: LoadGate::default(),
            filter: String::new(),
            filter_focus: cx.focus_handle(),
            selected: None,
            graph: GraphModel::default(),
            graph_scroll: ScrollHandle::new(),
            graph_query: String::new(),
            graph_focus: cx.focus_handle(),
            graph_selected: None,
            graph_menu: None,
            diff: DiffModel::default(),
            diff_scroll: ScrollHandle::new(),
            detail: DetailModel::default(),
            detail_scroll: ScrollHandle::new(),
            sidebar_width: theme::SIDEBAR_DEFAULT_WIDTH_PX,
            drag: None,
            stop,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let generation = self.loads.begin();
        let loading = self.runtime.load(self.path.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_REPOSITORY, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_load(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_load(
        &mut self,
        generation: u64,
        outcome: Result<RepositoryData>,
        cx: &mut Context<Self>,
    ) {
        if !self.loads.admits(generation) {
            return;
        }
        self.state = match outcome {
            Ok(data) => {
                self.graph.set_refs(&data.branches);
                self.clear_selection();
                self.graph.begin_reload();
                self.load_page(cx);
                RepositoryState::Ready(data)
            }
            Err(error) => match unavailable_reason(&error) {
                Some(reason) => RepositoryState::Unavailable(reason),
                None => {
                    self.messages.update(cx, |messages, cx| {
                        messages.push(copy::REPOSITORY_LOAD_FAILED, Some(error.to_string()), cx)
                    });
                    RepositoryState::Failed
                }
            },
        };
        cx.notify();
    }

    fn load_page(&mut self, cx: &mut Context<Self>) {
        let request = match self.graph.request() {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => {
                self.report_history_failure(error.to_string(), cx);
                return;
            }
        };
        let generation = request.generation;
        let loading = self.runtime.graph_page(self.path.clone(), request);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_HISTORY, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_page(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_page(&mut self, generation: u64, outcome: Result<GraphPage>, cx: &mut Context<Self>) {
        match self.graph.apply(generation, outcome) {
            PageEffect::Restart => {
                self.clear_selection();
                self.graph.begin_reload();
                self.load_page(cx);
            }
            PageEffect::Failed(detail) | PageEffect::Unavailable(detail) => {
                self.report_history_failure(detail, cx)
            }
            PageEffect::Stale | PageEffect::Applied => {}
        }
        cx.notify();
    }

    fn report_history_failure(&self, detail: String, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(copy::HISTORY_LOAD_FAILED, Some(detail), cx));
    }

    fn apply_watch(&mut self, event: RepositoryWatchEvent, cx: &mut Context<Self>) {
        if let Some(reason) = event.unavailable_reason {
            self.state = RepositoryState::Unavailable(reason);
            cx.notify();
        } else if let Some(detail) = event.error {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::REPOSITORY_WATCH_FAILED, Some(detail), cx)
            });
        } else {
            self.reload(cx);
        }
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = Some(id.to_owned());
        cx.notify();
    }

    fn clear_selection(&mut self) {
        self.graph_selected = None;
        self.detail.reset();
    }

    fn select_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.graph_selected = Some(sha.to_owned());
        self.graph_menu = None;
        self.load_diff(sha, cx);
        self.load_detail(sha, cx);
        cx.notify();
    }

    fn load_detail(&mut self, sha: &str, cx: &mut Context<Self>) {
        let Some((node, date)) = self.graph.detail(sha) else {
            self.detail.mark_commit_missing();
            return;
        };
        let parents = node.parents.clone();
        let generation = self.detail.begin(CommitHeader::new(node, date));
        self.detail_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let loading = self.runtime.commit_files(self.path.clone(), sha.to_owned(), parents);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_DETAIL, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_detail(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_detail(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFileSummary>>,
        cx: &mut Context<Self>,
    ) {
        if let DetailEffect::Failed(detail) = self.detail.apply(generation, outcome) {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::DETAIL_LOAD_FAILED, Some(detail), cx)
            });
        }
        cx.notify();
    }

    fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(file) = self.detail.select(index) else {
            return;
        };
        match self.diff.locate_file(&file.title) {
            FileLocation::Row(row) => self
                .diff_scroll
                .set_offset(gpui::point(px(0.0), px(-(row as f32) * theme::COMMIT_ROW_HEIGHT_PX))),
            FileLocation::Pending => {}
            FileLocation::Missing => self.messages.update(cx, |messages, cx| {
                messages.push(copy::DETAIL_FILE_NOT_IN_DIFF, Some(file.title.to_string()), cx)
            }),
        }
        cx.notify();
    }

    fn load_diff(&mut self, sha: &str, cx: &mut Context<Self>) {
        let short = sha.chars().take(theme::SHORT_SHA_LEN).collect::<String>();
        let Some(parents) = self.graph.parents(sha) else {
            let error = Error::Validation { reason: copy::DIFF_PARENTS_UNKNOWN.to_owned() };
            if let DiffEffect::Failed(detail) = self.diff.reject(&short, &error) {
                self.messages.update(cx, |messages, cx| {
                    messages.push(copy::DIFF_LOAD_FAILED, Some(detail), cx)
                });
            }
            return;
        };
        let generation = self.diff.begin(&short);
        self.diff_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let loading = self.runtime.commit_diff(self.path.clone(), sha.to_owned(), parents);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_DIFF, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_diff(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_diff(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFile>>,
        cx: &mut Context<Self>,
    ) {
        match self.diff.apply(generation, outcome) {
            DiffEffect::Applied => self.load_images(generation, cx),
            DiffEffect::Failed(detail) => self
                .messages
                .update(cx, |messages, cx| messages.push(copy::DIFF_LOAD_FAILED, Some(detail), cx)),
            DiffEffect::Stale => {}
        }
        cx.notify();
    }

    fn load_images(&mut self, generation: u64, cx: &mut Context<Self>) {
        for oid in self.diff.pending_images() {
            let loading = self.runtime.image_blob(self.path.clone(), oid.clone());
            let messages = self.messages.clone();
            let jobs = self.jobs.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let outcome = track(&jobs, &messages, copy::JOB_LOADING_IMAGE, loading, cx).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.apply_image(generation, &oid, outcome, cx));
                }
            })
            .detach();
        }
    }

    fn apply_image(
        &mut self,
        generation: u64,
        oid: &str,
        outcome: Result<ImageBlobRead>,
        cx: &mut Context<Self>,
    ) {
        if let DiffEffect::Failed(detail) = self.diff.apply_image(generation, oid, outcome) {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::IMAGE_LOAD_FAILED, Some(detail), cx)
            });
        }
        cx.notify();
    }

    fn set_layout(&mut self, layout: DiffLayout, cx: &mut Context<Self>) {
        self.diff.set_layout(layout);
        cx.notify();
    }

    fn toggle_menu(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.graph_menu =
            if self.graph_menu.as_deref() == Some(sha) { None } else { Some(sha.to_owned()) };
        cx.notify();
    }

    fn begin_drag(&mut self, pointer_x: f32, cx: &mut Context<Self>) {
        self.drag = Some((pointer_x, self.sidebar_width));
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((origin_x, origin_width)) = self.drag else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            self.sidebar_width = (origin_width + f32::from(event.position.x) - origin_x)
                .clamp(theme::SIDEBAR_MIN_WIDTH_PX, theme::SIDEBAR_MAX_WIDTH_PX);
        } else {
            self.drag = None;
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let branch = match &self.state {
            RepositoryState::Ready(data) => data.current_branch().map(str::to_owned),
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .px(px(theme::PANEL_PADDING_X_PX))
            .py_2()
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .child(div().debug_selector(|| REPOSITORY_BACK_ID.to_owned()).child(action_button(
                REPOSITORY_BACK_ID,
                copy::BACK_TO_DASHBOARD,
                true,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(RepositoryEvent::Closed)),
            )))
            .child(div().text_sm().child(SharedString::from(self.path.display().to_string())))
            .children(branch.map(|name| {
                div()
                    .font_family(theme::MONO_FONT_FAMILY)
                    .text_sm()
                    .text_color(rgb(theme::TEAL))
                    .child(SharedString::from(name))
            }))
    }

    fn ready(&self, data: &RepositoryData, window: &Window, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let select_entity = entity.clone();
        let on_select: SelectRef = Rc::new(move |id: &str, cx: &mut App| {
            select_entity.update(cx, |view, cx| view.select(id, cx));
        });
        let focused = self.filter_focus.is_focused(window);
        let filter = div().debug_selector(|| SIDEBAR_FILTER_SELECTOR.to_owned()).child(
            search_field(
                SIDEBAR_FILTER_ID,
                &self.filter,
                copy::SIDEBAR_FILTER_PLACEHOLDER,
                focused,
            )
            .track_focus(&self.filter_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.filter_focus, cx)
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if let Some(query) = edited_query(&this.filter, &event.keystroke) {
                    this.filter = query;
                    cx.notify();
                }
            })),
        );
        let focused = self.graph_focus.is_focused(window);
        let search = search_field(
            GRAPH_SEARCH_ID,
            &self.graph_query,
            copy::HISTORY_SEARCH_PLACEHOLDER,
            focused,
        )
        .track_focus(&self.graph_focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.graph_focus, cx)),
        )
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if let Some(query) = edited_query(&this.graph_query, &event.keystroke) {
                this.graph_query = query;
                cx.notify();
            }
        }));
        let on_commit: CommitAction = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.select_commit(sha, cx));
            })
        };
        let on_menu: CommitAction = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.toggle_menu(sha, cx));
            })
        };
        let history = commit_graph(
            div().child(search),
            &CommitGraph {
                model: &self.graph,
                query: &self.graph_query,
                scroll: &self.graph_scroll,
                selected: self.graph_selected.as_deref(),
                menu: self.graph_menu.as_deref(),
            },
            &on_commit,
            &on_menu,
        );
        let on_layout: LayoutAction = {
            let entity = entity.clone();
            Rc::new(move |layout: DiffLayout, cx: &mut App| {
                entity.update(cx, |view, cx| view.set_layout(layout, cx));
            })
        };
        let diff = diff_viewer(
            &DiffViewer { model: &self.diff, scroll: &self.diff_scroll, hunk_action: None },
            &on_layout,
        );
        let on_file: FileAction = {
            let entity = entity.clone();
            Rc::new(move |index: usize, cx: &mut App| {
                entity.update(cx, |view, cx| view.select_file(index, cx));
            })
        };
        let detail = commit_detail(
            &CommitDetail { model: &self.detail, scroll: &self.detail_scroll },
            &on_file,
        );
        let sections = sidebar_sections(data, &self.filter);
        let sidebar = repository_sidebar(
            filter,
            &sections,
            self.selected.as_deref(),
            &on_select,
            self.sidebar_width,
        );
        let handle = split_handle(SPLIT_HANDLE_ID, self.drag.is_some()).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.begin_drag(f32::from(event.position.x), cx)
            }),
        );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(data.operation().map(|operation| {
                div()
                    .debug_selector(|| OPERATION_BANNER_SELECTOR.to_owned())
                    .px(px(theme::PANEL_PADDING_X_PX))
                    .py(px(theme::OPERATION_BANNER_PADDING_Y_PX))
                    .bg(rgb(theme::SURFACE_RAISED))
                    .text_sm()
                    .text_color(rgb(theme::WARNING))
                    .child(operation.banner())
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(handle)
                    .child(workbench(history, diff, detail)),
            )
    }
}

fn slot(label: &'static str, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .flex_1()
        .min_w_0()
        .p_3()
        .border_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .child(muted_text(label))
}

fn workbench(history: Div, diff: Div, detail: Div) -> Div {
    div().flex().flex_col().flex_1().min_w_0().child(history).child(diff).child(
        div().flex().flex_none().child(detail).child(slot(copy::SLOT_STATUS, SLOT_STATUS_SELECTOR)),
    )
}

async fn follow(
    view: &WeakEntity<RepositoryView>,
    messages: &Entity<MessageCentre>,
    watching: RuntimeFuture<RepositoryWatch>,
    cx: &mut AsyncApp,
) {
    let mut watch = match watching.await {
        Ok(watch) => watch,
        Err(error) => {
            if unavailable_reason(&error).is_none() {
                deliver_from_task(
                    messages,
                    copy::REPOSITORY_WATCH_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
            return;
        }
    };
    while let Some(WatchMessage::Event(event)) = watch.next().await {
        let Some(entity) = view.upgrade() else {
            break;
        };
        entity.update(cx, |view, cx| view.apply_watch(event, cx));
    }
    if let Err(error) = watch.close().await {
        deliver_from_task(messages, copy::REPOSITORY_WATCH_FAILED, Some(error.to_string()), cx);
    }
}

impl Render for RepositoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.state, RepositoryState::Ready(_)) {
            let window = scrolled_rows(&self.graph_scroll, self.graph.len());
            if self.graph.wants_more(window.end) {
                self.load_page(cx);
            }
        }
        let body = match &self.state {
            RepositoryState::Loading => div().flex_1().p_4().child(empty_state(
                copy::REPOSITORY_LOADING,
                None,
                REPOSITORY_LOADING_SELECTOR,
            )),
            RepositoryState::Failed => div().flex_1().p_4().child(empty_state(
                copy::REPOSITORY_LOAD_FAILED,
                None,
                REPOSITORY_FAILED_SELECTOR,
            )),
            RepositoryState::Unavailable(reason) => div().flex_1().p_4().child(empty_state(
                copy::REPOSITORY_UNAVAILABLE,
                Some(unavailable_line(*reason)),
                REPOSITORY_UNAVAILABLE_SELECTOR,
            )),
            RepositoryState::Ready(data) => {
                let data = data.clone();
                self.ready(&data, window, cx)
            }
        };
        div()
            .debug_selector(|| REPOSITORY_VIEW_SELECTOR.to_owned())
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::BACKGROUND))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .child(self.toolbar(cx))
            .child(body)
    }
}
