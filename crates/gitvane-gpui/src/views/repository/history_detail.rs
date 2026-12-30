use crate::views::bind;
use std::rc::Rc;
use std::time::SystemTime;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, EventEmitter, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Point, Render, ScrollHandle, Window,
};

use super::{RepositoryState, RepositoryView};
use crate::model::times::epoch_seconds;
use crate::model::{AgentMarkView, DetailModel, SplitLayout};
use crate::molecules::IssueClick;
use crate::organisms::{CommitDetail, DetailActions, DetailIntent, commit_detail, inspector_panel};

pub(super) enum HistoryDetailEvent {
    File(usize),
    FileContext(usize, Point<Pixels>),
    Intent(DetailIntent),
    IssueOpen(String, IssueClick, Point<Pixels>),
    IssueHover(String, bool, Point<Pixels>),
    Key(KeyDownEvent),
}

pub(super) struct DetailProps {
    pub model: Rc<DetailModel>,
    pub scroll: ScrollHandle,
    pub layout: SplitLayout,
    pub issue_prefixes: Rc<[String]>,
    pub issue_provider_path: Option<Rc<str>>,
    pub focus: FocusHandle,
    pub agent_mark: Option<AgentMarkView>,
}

pub(super) struct HistoryDetail {
    props: DetailProps,
}

impl HistoryDetail {
    pub(super) fn new(props: DetailProps) -> Self {
        Self { props }
    }

    pub(super) fn show(&mut self, props: DetailProps, cx: &mut Context<Self>) {
        self.props = props;
        cx.notify();
    }
}

impl EventEmitter<HistoryDetailEvent> for HistoryDetail {}

impl Render for HistoryDetail {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let props = &self.props;
        let entity = cx.entity();
        let actions = DetailActions {
            on_file: forward!(entity; (index: usize) => HistoryDetailEvent::File(index)),
            on_file_context: forward!(entity; (index: usize, position: Point<Pixels>) =>
                HistoryDetailEvent::FileContext(index, position)),
            on_intent: forward!(entity; (intent: DetailIntent) =>
                HistoryDetailEvent::Intent(intent)),
            on_issue: forward!(entity; (key: &str, click: IssueClick, position: Point<Pixels>) =>
                HistoryDetailEvent::IssueOpen(key.to_owned(), click, position)),
            on_issue_hover: forward!(entity;
                (key: &str, entered: bool, position: Point<Pixels>) =>
                HistoryDetailEvent::IssueHover(key.to_owned(), entered, position)),
        };
        commit_detail(
            &CommitDetail {
                model: &props.model,
                scroll: &props.scroll,
                layout: &props.layout,
                issue_binding: ReferenceBinding {
                    prefixes: &props.issue_prefixes,
                    provider_path: props.issue_provider_path.as_deref(),
                },
                now: epoch_seconds(SystemTime::now()),
                agent_mark: props.agent_mark.as_ref(),
            },
            &actions,
        )
        .track_focus(&props.focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.props.focus, cx)),
        )
        .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
            cx.emit(HistoryDetailEvent::Key(event.clone()))
        }))
    }
}

impl RepositoryView {
    pub(super) fn push_history_detail(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        let (issue_prefixes, issue_provider_path) = self.settings.shared_issue_binding();
        let props = DetailProps {
            model: Rc::clone(&self.detail),
            scroll: self.detail_scroll.clone(),
            layout: self.inspector,
            issue_prefixes,
            issue_provider_path,
            focus: self.files_focus.clone(),
            agent_mark: self
                .detail
                .header()
                .and_then(|header| self.agent_marks.mark(&header.sha))
                .cloned(),
        };
        match self.history_scopes.detail.clone() {
            Some(detail) => detail.update(cx, |detail, cx| detail.show(props, cx)),
            None => {
                let detail = cx.new(|_| HistoryDetail::new(props));
                cx.subscribe(&detail, |this, _, event: &HistoryDetailEvent, cx| {
                    this.on_history_detail(event, cx)
                })
                .detach();
                self.history_scopes.detail = Some(detail);
                cx.notify();
            }
        }
    }

    fn on_history_detail(&mut self, event: &HistoryDetailEvent, cx: &mut Context<Self>) {
        match event {
            HistoryDetailEvent::File(index) => self.select_file(*index, cx),
            HistoryDetailEvent::FileContext(index, position) => {
                self.open_file_menu(*index, *position, cx)
            }
            HistoryDetailEvent::Intent(intent) => self.detail_intent(intent.clone(), cx),
            HistoryDetailEvent::IssueOpen(key, click, position) => {
                self.open_issue(key, click.clone(), *position, cx)
            }
            HistoryDetailEvent::IssueHover(key, entered, position) => {
                self.hover_pill_card(key, *entered, *position, cx)
            }
            HistoryDetailEvent::Key(event) => self.files_key(event, cx),
        }
    }

    pub(super) fn working_pane(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let on_intent = bind(&cx.entity(), Self::detail_intent);
        let panel = inspector_panel(
            &self.inspector,
            self.working_title(),
            &on_intent,
            self.status_column(cx).into_any_element(),
        )
        .track_focus(&self.files_focus)
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if this.files_focus.is_focused(window) {
                this.working_key(event, cx)
            }
        }));
        Some(panel.into_any_element())
    }
}
