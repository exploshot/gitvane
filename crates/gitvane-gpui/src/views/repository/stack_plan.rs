use gpui::Context;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{
    GraphModel, PLAN_COMMIT_CANDIDATES, PlanCommit, PlanContext, PlanEffect, RepositorySurface,
    SaveNext, StackModel, StackPlanAction,
};
use crate::organisms::{PlanHandler, StackPlanSurface};
use shared_types::RefKind;

pub(super) fn plan_context<'a>(
    state: &'a RepositoryState,
    graph: &GraphModel,
    stack: &'a StackModel,
) -> PlanContext<'a> {
    let branches = match state {
        RepositoryState::Ready(data) => data
            .branches
            .iter()
            .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
            .map(|branch| branch.name.as_str())
            .collect(),
        _ => Vec::new(),
    };
    let commits = graph
        .recent_commits(PLAN_COMMIT_CANDIDATES)
        .into_iter()
        .map(|row| PlanCommit { oid: row.sha, short: row.short, summary: row.summary })
        .collect();
    PlanContext { branches, commits, owned: stack.owned_branches() }
}

impl RepositoryView {
    pub fn open_stack_plan(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        self.open_surface(RepositorySurface::Stack, cx);
        self.stack_plan_action(StackPlanAction::Open, cx);
    }

    pub(super) fn stack_plan_action(&mut self, action: StackPlanAction, cx: &mut Context<Self>) {
        let context = plan_context(&self.state, &self.graph, &self.stack);
        let effect = self.stack_plan.apply(action, &context);
        self.handle_plan_effect(effect, cx);
        cx.notify();
    }

    fn handle_plan_effect(&mut self, effect: PlanEffect, cx: &mut Context<Self>) {
        match effect {
            PlanEffect::Unchanged => {}
            PlanEffect::Edited => self.save_plan(cx),
            PlanEffect::Load => self.load_plan(cx),
            PlanEffect::Discard => self.discard_plan(cx),
            PlanEffect::Create => {
                self.stack_plan.defer_create();
                self.save_plan(cx);
            }
            PlanEffect::Refused(line) => self.refuse_management(line, cx),
        }
    }

    pub(super) fn load_plan(&mut self, cx: &mut Context<Self>) {
        if !self.stack_plan.begin_load() {
            return;
        }
        let reading = self.runtime.read_stack_plan(self.path.clone());
        self.spawn_tracked(None::<&'static str>, reading, cx, |view, outcome, cx| {
            match outcome {
                Ok((draft, trunk)) => {
                    let effect = view.stack_plan.loaded(draft, trunk);
                    view.handle_plan_effect(effect, cx);
                }
                Err(error) => {
                    view.stack_plan.load_failed();
                    view.report_operation_error(copy::STACK_PLAN_LOAD_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn save_plan(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.stack_plan.begin_save() else {
            return;
        };
        let saving = self.runtime.save_stack_plan(self.path.clone(), draft);
        self.spawn_tracked(None::<&'static str>, saving, cx, |view, outcome, cx| {
            match outcome {
                Ok(()) => match view.stack_plan.finish_save() {
                    SaveNext::Again => view.save_plan(cx),
                    SaveNext::Create => view.create_plan(cx),
                    SaveNext::Idle => {}
                },
                Err(error) => {
                    view.stack_plan.save_failed();
                    view.report_operation_error(copy::STACK_PLAN_SAVE_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn discard_plan(&mut self, cx: &mut Context<Self>) {
        let discarding = self.runtime.discard_stack_plan(self.path.clone());
        self.spawn_tracked(None::<&'static str>, discarding, cx, |view, outcome, cx| {
            match outcome {
                Ok(_) => view.stack_plan.finish_discard(),
                Err(error) => {
                    view.report_operation_error(copy::STACK_PLAN_DISCARD_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn create_plan(&mut self, cx: &mut Context<Self>) {
        if !self.stack_plan.begin_create() {
            return;
        }
        let creating = self.runtime.create_stack_from_plan(self.path.clone());
        self.spawn_tracked(copy::JOB_CREATING_STACK, creating, cx, |view, outcome, cx| {
            match outcome {
                Ok(stack) => {
                    view.stack_plan.finish_create(true);
                    view.reload(cx);
                    view.load_stacks(Some(stack.id.as_str().to_owned()), cx);
                }
                Err(error) => {
                    view.stack_plan.finish_create(false);
                    view.report_operation_error(copy::STACK_CREATE_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    pub(super) fn plan_surface(&self, cx: &mut Context<Self>) -> Option<StackPlanSurface> {
        let context = plan_context(&self.state, &self.graph, &self.stack);
        let view = self.stack_plan.view(&context)?;
        let on_action: PlanHandler = Self::bind(&cx.entity(), Self::stack_plan_action);
        Some(StackPlanSurface { view, on_action })
    }
}
