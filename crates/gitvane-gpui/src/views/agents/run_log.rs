use gpui::{App, Context, Entity, ScrollHandle, SharedString, Window, point, px};
use gpui_component::input::InputState;
use shared_errors::{Error, Result};
use shared_types::AgentRunId;
use texts::Caption;

use super::AgentsView;
use crate::atoms::{SearchInput, flow_width_px, jump_to_row};
use crate::copy;
use crate::messages::push_failure;
use crate::model::{CheckLog, ConsoleTab, LogContent, LogFold};
use crate::views::{apply_log_reveal, copy_log_to_clipboard, toggle_log_wrap};

type LogSourceKey = (Option<AgentRunId>, ConsoleTab, Option<String>);

pub(super) struct RunLogPane {
    pub log: CheckLog,
    pub scroll: ScrollHandle,
    lines: Vec<SharedString>,
    source: Option<LogSourceKey>,
    find: Option<SearchInput>,
}

impl RunLogPane {
    pub fn new() -> Self {
        Self {
            log: CheckLog::local(),
            scroll: ScrollHandle::new(),
            lines: Vec::new(),
            source: None,
            find: None,
        }
    }

    pub fn refresh(&mut self) {
        self.lines.clear();
    }

    pub fn fold(&mut self, fold: LogFold) {
        match fold {
            LogFold::Step(step) => self.log.toggle_step(step),
            LogFold::Group(group) => self.log.toggle_group(group),
        }
    }

    pub fn toggle_wrap(&mut self) {
        toggle_log_wrap(&mut self.log, &self.scroll);
    }

    pub fn copy(&self, cx: &mut App) -> Result<()> {
        copy_log_to_clipboard(Some(&self.log), cx)
    }

    fn show(
        &mut self,
        source: LogSourceKey,
        content: LogContent,
        follow: bool,
        window: &mut Window,
    ) {
        if self.source.as_ref() != Some(&source) {
            self.source = Some(source);
            self.log = CheckLog::local();
            self.lines.clear();
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        if self.lines == content.lines {
            return;
        }
        self.log.show_lines(&content.lines, content.dropped as u64 + 1);
        self.lines = content.lines;
        if follow {
            let heights = self.log.row_heights(flow_width_px(&self.scroll));
            jump_to_row(&self.scroll, &heights, usize::MAX);
            window.request_animation_frame();
        }
    }
}

impl AgentsView {
    pub(super) fn prepare_run_log(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let console = self.runs.console();
        let artifact = console.artifact.as_ref().map(|cursor| cursor.artifact_id.clone());
        let source = (self.selected_run_id(), console.tab, artifact);
        let follow = console.follow;
        let content = self.runs.log_content();
        self.run_log.show(source, content, follow, window);
        let find = self.run_log.find.get_or_insert_with(|| {
            SearchInput::with_enter(
                copy::REVIEW_CHECK_LOG_FIND_PLACEHOLDER,
                window,
                cx,
                |view: &mut Self, query, _, cx| {
                    view.run_log.log.find.set_query(query);
                    cx.notify();
                },
                |view: &mut Self, forward, cx| view.find_in_run_log(forward, cx),
            )
        });
        find.relabel(window, cx);
        find.sync(self.run_log.log.find.query(), window, cx);
        let state = find.state().clone();
        apply_log_reveal(&mut self.run_log.log, &self.run_log.scroll, window);
        state
    }

    fn find_in_run_log(&mut self, forward: bool, cx: &mut Context<Self>) {
        let log = &mut self.run_log.log;
        if log.query_pending() {
            if let Some(reason) = log.find_refusal() {
                let error = Error::Validation { reason: reason.to_owned() };
                return self.report_run_log(&error, copy::REVIEW_CHECK_LOG_FAILED, cx);
            }
            log.search_shown_lines();
        }
        log.step(forward);
        cx.notify();
    }

    pub(super) fn report_run_log(
        &self,
        error: &Error,
        summary: impl Into<Caption>,
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
        push_failure(&self.messages, summary, error, cx);
    }
}
