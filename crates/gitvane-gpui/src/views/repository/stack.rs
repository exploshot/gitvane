use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Stateful,
    WeakEntity, Window,
};

use super::{RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::{STACK_INITIAL_INPUT_ID, STACK_INPUT_ID, STACK_TRUNK_INPUT_ID};
use crate::jobs::track;
use crate::model::{StackAction, StackField, StackOutcome, StackPlan, StackRefusal};
use crate::organisms::{StackHandler, stack_panel, stack_toolbar};

impl RepositoryView {
    pub(super) fn stack_action(&mut self, action: StackAction, cx: &mut Context<Self>) {
        match action {
            StackAction::Open => {
                self.settings.close();
                self.management.close();
                self.stack.open();
                self.load_stacks(None, cx);
            }
            StackAction::Close => self.stack.close(),
            StackAction::Refresh => {
                let wanted = self.stack.selected_id();
                self.load_stacks(wanted, cx);
            }
            StackAction::Select(index) => match self.stack.selection_for(index) {
                Ok(id) => {
                    self.stack.clear_preview();
                    self.load_stacks(Some(id), cx);
                }
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::Preview => self.run_stack(self.stack.preview_plan(), cx),
            StackAction::Apply => {
                if let Err(refusal) = self.stack.request_apply() {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::DiscardPreview => self.stack.clear_preview(),
            StackAction::Continue(index) => self.run_stack(self.stack.continue_plan(index), cx),
            StackAction::Skip(index) => self.run_stack(self.stack.skip_plan(index), cx),
            StackAction::Adopt(index) => self.run_stack(self.stack.adopt_plan(index), cx),
            StackAction::Checkout(index) => self.run_stack(self.stack.checkout_plan(index), cx),
            StackAction::Rename => self.run_stack(self.stack.rename_plan(), cx),
            StackAction::Create => self.run_stack(self.stack.create_plan(), cx),
            StackAction::Abort(index) => {
                if let Err(refusal) = self.stack.request_abort(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::Restore(index) => {
                if let Err(refusal) = self.stack.request_restore(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::Confirm => {
                if let Some(plan) = self.stack.confirm() {
                    self.spawn_stack_plan(plan, cx);
                }
            }
            StackAction::Cancel => self.stack.cancel(),
            StackAction::ToggleCommits(index) => {
                if let Err(refusal) = self.stack.toggle_commits(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::History(index) => self.reveal_stack_history(index, None, cx),
            StackAction::HistoryCommit(index, commit) => {
                self.reveal_stack_history(index, Some(commit), cx);
            }
        }
        cx.notify();
    }

    fn reveal_stack_history(
        &mut self,
        index: usize,
        commit: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        match self.stack.history_oid(index, commit) {
            Ok(oid) => self.reveal_commit(&oid, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn run_stack(&mut self, plan: Result<StackPlan, StackRefusal>, cx: &mut Context<Self>) {
        match plan {
            Ok(plan) => self.spawn_stack_plan(plan, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    pub(super) fn load_stacks(&mut self, wanted: Option<String>, cx: &mut Context<Self>) {
        let generation = self.stack.begin_load();
        let reading = self.runtime.read_stacks(self.path.clone(), wanted);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_STACKS, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if !view.stack.admits(generation) {
                        return;
                    }
                    match outcome {
                        Ok(data) => view.stack.set_data(data),
                        Err(error) => {
                            view.stack.finish_failed_load();
                            view.report_operation_error(copy::STACK_LOAD_FAILED, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_stack_plan(&mut self, plan: StackPlan, cx: &mut Context<Self>) {
        let job = plan.job();
        let failure = plan.failure();
        let generation = self.stack.generation();
        let working = self.runtime.run_stack_plan(self.path.clone(), plan);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(StackOutcome::Previewed(preview)) => {
                            if view.stack.admits(generation) {
                                view.stack.set_preview(*preview);
                            }
                        }
                        Ok(StackOutcome::Done) => {
                            view.announce(copy::STACK_DONE, cx);
                            view.stack.clear_preview();
                            view.stack.clear_drafts();
                            view.reload(cx);
                        }
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn stack_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        stack_toolbar(self.stack.is_open(), enabled, &self.stack_handler(cx))
    }

    pub(super) fn stack_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.stack.is_open() || !matches!(self.state, RepositoryState::Ready(_)) {
            return None;
        }
        let inputs = vec![
            self.stack_input(
                StackField::Name,
                STACK_INPUT_ID,
                copy::STACK_NAME_PLACEHOLDER,
                &self.stack_focus,
                window,
                cx,
            ),
            self.stack_input(
                StackField::Trunk,
                STACK_TRUNK_INPUT_ID,
                copy::STACK_TRUNK_PLACEHOLDER,
                &self.stack_trunk_focus,
                window,
                cx,
            ),
            self.stack_input(
                StackField::Initial,
                STACK_INITIAL_INPUT_ID,
                copy::STACK_INITIAL_PLACEHOLDER,
                &self.stack_initial_focus,
                window,
                cx,
            ),
        ];
        Some(stack_panel(
            &self.stack.body(),
            inputs,
            self.stack.confirmation(),
            &self.stack_handler(cx),
        ))
    }

    fn stack_input(
        &self,
        field: StackField,
        id: &'static str,
        placeholder: &'static str,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = focus.clone();
        search_field(id, self.stack.draft(field), placeholder, focus.is_focused(window))
            .track_focus(focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if let Some(draft) = edited_query(this.stack.draft(field), &event.keystroke) {
                    this.stack.set_draft(field, draft);
                    cx.notify();
                }
            }))
    }

    fn stack_handler(&self, cx: &mut Context<Self>) -> StackHandler {
        let entity = cx.entity();
        Rc::new(move |action: StackAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.stack_action(action, cx))
        })
    }
}
