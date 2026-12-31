use gitvane_core::pull_request_deferrals::{
    PullRequestDeferral, format_defer_minutes, is_deferred, parse_defer_minutes,
};
use gpui::{AnyElement, Context, KeyDownEvent};
use shared_errors::Result;

use super::{PullRequestPanel, forward};
use crate::copy;
use crate::element_ids::KEY_Z;
use crate::model::{DEFAULT_DEFER_MINUTES, DeferAction, DeferPrompt, unix_millis};
use crate::organisms::defer_pull_request_modal;
use crate::pull_requests::now_seconds;

impl PullRequestPanel {
    pub(super) fn apply_deferrals(
        &mut self,
        stored: Result<Vec<PullRequestDeferral>>,
        cx: &mut Context<Self>,
    ) {
        match stored {
            Ok(records) => {
                self.deferrals = records
                    .into_iter()
                    .map(|record| (record.pull_request_key.clone(), record))
                    .collect();
            }
            Err(error) => {
                self.deferrals.clear();
                self.report_error(copy::PR_DEFER_LOAD_FAILED, &error, cx);
            }
        }
    }

    pub(super) fn refresh_clock(&mut self, cx: &mut Context<Self>) -> bool {
        match now_seconds() {
            Ok(now) => {
                self.now_seconds = now;
                true
            }
            Err(error) => {
                self.report_error(copy::PR_CLOCK_FAILED, &error, cx);
                false
            }
        }
    }

    pub(super) fn defer_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let keystroke = &event.keystroke;
        if keystroke.key != KEY_Z || keystroke.modifiers.modified() {
            return false;
        }
        self.toggle_selected_deferral(cx);
        true
    }

    pub(super) fn toggle_selected_deferral(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if !self.refresh_clock(cx) {
            return;
        }
        let now_ms = unix_millis(self.now_seconds);
        if self.deferrals.get(&row.key).is_some_and(|found| is_deferred(found, now_ms)) {
            self.undefer(row.key, cx);
            return;
        }
        self.open_defer_prompt(cx);
    }

    pub(super) fn open_defer_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let last = self.runtime.last_defer_minutes();
        self.spawn_tracked(None, last, cx, move |panel, outcome, cx| match outcome {
            Ok(minutes) => {
                panel.defer_prompt = Some(DeferPrompt {
                    key: row.key,
                    reference: row.reference,
                    text: format_defer_minutes(match minutes {
                        Some(last_used) => last_used,
                        None => DEFAULT_DEFER_MINUTES,
                    }),
                });
            }
            Err(error) => panel.report_error(copy::PR_DEFER_FAILED, &error, cx),
        });
    }

    fn undefer(&mut self, key: String, cx: &mut Context<Self>) {
        let work = self.runtime.undefer(key.clone());
        self.spawn_tracked(None, work, cx, move |panel, outcome, cx| match outcome {
            Ok(()) => {
                panel.deferrals.remove(&key);
                panel.deferrals_changed(cx);
            }
            Err(error) => panel.report_error(copy::PR_UNDEFER_FAILED, &error, cx),
        });
    }

    pub(super) fn defer_action(&mut self, action: DeferAction, cx: &mut Context<Self>) {
        let Some(prompt) = self.defer_prompt.as_mut() else {
            return;
        };
        match action {
            DeferAction::Edit(text) => prompt.text = text,
            DeferAction::Preset(minutes) => prompt.text = format_defer_minutes(minutes),
            DeferAction::Cancel => self.defer_prompt = None,
            DeferAction::Submit => self.submit_defer(cx),
        }
        cx.notify();
    }

    fn submit_defer(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.defer_prompt.clone() else {
            return;
        };
        let started = parse_defer_minutes(&prompt.text)
            .and_then(|minutes| Ok((minutes, unix_millis(now_seconds()?))));
        let (minutes, now_ms) = match started {
            Ok(started) => started,
            Err(error) => {
                self.report_error(copy::PR_DEFER_FAILED, &error, cx);
                return;
            }
        };
        self.defer_prompt = None;
        let work = self.runtime.defer(prompt.key, now_ms, minutes);
        self.spawn_tracked(
            Some(copy::JOB_DEFERRING_PULL_REQUEST).map(|text| text.as_str()),
            work,
            cx,
            move |panel, outcome, cx| match outcome {
                Ok(record) => {
                    panel.deferrals.insert(record.pull_request_key.clone(), record);
                    panel.deferrals_changed(cx);
                }
                Err(error) => panel.report_error(copy::PR_DEFER_FAILED, &error, cx),
            },
        );
    }

    fn deferrals_changed(&mut self, cx: &mut Context<Self>) {
        self.rebuild(cx);
        if self.selected.is_some() && self.selected_row().is_none() {
            self.selected = None;
            self.clear_previews();
            self.ci = None;
            self.conversation = None;
        }
        cx.notify();
    }

    pub(super) fn defer_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.defer_prompt.as_ref()?;
        let handler = forward(cx.entity(), Self::defer_action);
        Some(defer_pull_request_modal(prompt, &handler, &self.defer_focus))
    }
}
