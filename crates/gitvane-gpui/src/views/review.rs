use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Render, ScrollHandle,
    SharedString, WeakEntity, Window, point, px,
};
use shared_errors::Error;

use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::{DiffLayout, ProviderReviewModel, ReviewTarget, is_browsable};
use crate::molecules::GapAction;
use crate::organisms::{
    CloseAction, DiffViewer, FocusAction, HunkStepAction, LayoutAction, ReviewAction,
    ReviewHandler, ReviewWorkspace, diff_viewer, review_workspace, step_hunk,
};
use crate::runtime::RepositoryRuntime;

pub enum ReviewEvent {
    Closed,
}

pub struct ReviewView {
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    model: ProviderReviewModel,
    scroll: ScrollHandle,
    close_focus: FocusHandle,
    diff_focused: bool,
}

impl EventEmitter<ReviewEvent> for ReviewView {}

impl ReviewView {
    pub fn new(
        runtime: RepositoryRuntime,
        target: ReviewTarget,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            runtime,
            messages,
            jobs,
            model: ProviderReviewModel::new(target),
            scroll: ScrollHandle::new(),
            close_focus: cx.focus_handle(),
            diff_focused: false,
        };
        view.load(cx);
        view
    }

    pub fn target(&self) -> &ReviewTarget {
        self.model.target()
    }

    fn report(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
    }

    fn report_diagnostics(&self, lines: &[String], cx: &mut Context<Self>) {
        if !lines.is_empty() {
            self.messages.update(cx, |messages, cx| {
                messages.push_lines(MessageSeverity::Warning, copy::REVIEW_DIAGNOSTICS, lines, cx)
            });
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let generation = self.model.begin();
        let target = self.model.target();
        let loading = self.runtime.provider_review(target.repository(), target.number);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_REVIEW, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(detail) => {
                            let diagnostics: Vec<String> = detail
                                .diagnostics
                                .iter()
                                .map(|diagnostic| diagnostic.message.clone())
                                .collect();
                            match view.model.apply(generation, detail) {
                                Ok(true) => view.report_diagnostics(&diagnostics, cx),
                                Ok(false) => {}
                                Err(error) => view.report(copy::REVIEW_DIFF_FAILED, &error, cx),
                            }
                        }
                        Err(error) => {
                            if view.model.fail(generation) {
                                view.report(copy::REVIEW_LOAD_FAILED, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        if let Err(error) = self.model.select(index) {
            self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        if let Err(error) = self.model.step_file(delta) {
            self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
        }
    }

    fn step_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        step_hunk(self.model.diff(), &self.scroll, forward);
        cx.notify();
    }

    fn open_provider(&self, cx: &mut Context<Self>) {
        match self.model.request().map(|request| request.web_url.as_str()) {
            Some(url) if is_browsable(url) => cx.open_url(url),
            _ => self.messages.update(cx, |messages, cx| {
                messages.push(copy::REVIEW_OPEN_FAILED, Some(self.model.target().tab_title()), cx)
            }),
        }
    }

    pub fn handle(&mut self, action: ReviewAction, cx: &mut Context<Self>) {
        match action {
            ReviewAction::Back => cx.emit(ReviewEvent::Closed),
            ReviewAction::Refresh => self.load(cx),
            ReviewAction::OpenProvider => self.open_provider(cx),
            ReviewAction::CopyOid => {
                if let Some(request) = self.model.request() {
                    cx.write_to_clipboard(ClipboardItem::new_string(request.head_oid.clone()));
                }
            }
            ReviewAction::ToggleDescription => self.model.toggle_description(),
            ReviewAction::SelectFile(index) => self.select(index, cx),
            ReviewAction::ToggleDirectory(path) => {
                if let Err(error) = self.model.toggle_directory(&path) {
                    self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
                }
            }
            ReviewAction::PreviousFile => self.step(-1, cx),
            ReviewAction::NextFile => self.step(1, cx),
            ReviewAction::DiffHunk { forward } => self.step_hunk(forward, cx),
        }
        cx.notify();
    }
}

impl Render for ReviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let on_action: ReviewHandler = {
            let entity = entity.clone();
            Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.handle(action, cx))
            })
        };
        let on_layout: LayoutAction = {
            let entity = entity.clone();
            Rc::new(move |layout: DiffLayout, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.model.diff_mut().set_layout(layout);
                    cx.notify();
                })
            })
        };
        let on_focus: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.diff_focused = !view.diff_focused;
                    cx.notify();
                })
            })
        };
        let on_close: CloseAction = {
            let entity = entity.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.model.deselect();
                    cx.notify();
                })
            })
        };
        let no_context: GapAction = Rc::new(|_, _, _, _| {});
        let no_less: FocusAction = Rc::new(|_| {});
        let on_hunk_step: HunkStepAction = {
            let entity = entity.clone();
            Rc::new(move |forward: bool, cx: &mut App| {
                entity.update(cx, |view, cx| view.step_hunk(forward, cx))
            })
        };
        let diff = diff_viewer(
            &DiffViewer {
                model: self.model.diff(),
                scroll: &self.scroll,
                hunk_action: None,
                line_action: None,
                focused: self.diff_focused,
                on_focus: &on_focus,
                on_close: &on_close,
                close_focus: &self.close_focus,
                on_edit: None,
                on_context: &no_context,
                on_less_all: &no_less,
                on_hunk_step: &on_hunk_step,
                dependencies: None,
                agent_markers: None,
            },
            &on_layout,
        );
        let header = self.model.header();
        let target = self.model.target();
        review_workspace(
            &ReviewWorkspace {
                header: header.as_ref(),
                title: SharedString::from(target.tab_title()),
                state: target.state.as_ref(),
                availability: self.model.availability(),
                description_open: self.model.description_open(),
                rows: self.model.rows(),
                file_count: self.model.file_count(),
                files_empty: self.model.files_empty(),
                selected: self.model.selected(),
                truncated: self.model.truncated(),
                notice: self.model.file_notice(),
                diff_focused: self.diff_focused,
            },
            diff,
            &on_action,
        )
    }
}
