use gpui::Context;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{
    GraphModel, Listing, PLAN_COMMIT_CANDIDATES, PlacedCommit, PlanCommit, PlanContext, PlanEffect,
    PlanSeed, RepositorySurface, SaveNext, StackModel, StackPlanAction, StackPlanModel,
};
use crate::organisms::{PlanHandler, StackPlanSurface};
use crate::views::bind;
use gitvane_core::stack_plan::local_branch_names;

pub(super) fn plan_context<'a>(
    state: &'a RepositoryState,
    graph: &GraphModel,
    stack: &'a StackModel,
    plan: &StackPlanModel,
) -> PlanContext<'a> {
    let branches = match state {
        RepositoryState::Ready(data) => local_branch_names(&data.branches),
        _ => Vec::new(),
    };
    let recent = graph.recent_commits(PLAN_COMMIT_CANDIDATES).into_iter().enumerate();
    let mut commits: Vec<PlanCommit> = recent
        .map(|(index, row)| PlanCommit {
            oid: row.sha.to_string(),
            placed: Some(PlacedCommit {
                index,
                short: row.short.clone(),
                summary: row.summary.clone(),
            }),
        })
        .collect();
    for oid in plan.picked_oids() {
        if commits.iter().all(|commit| commit.oid != oid) {
            commits.push(picked_commit(graph, oid));
        }
    }
    PlanContext { branches, commits, owned: stack.owned_branches() }
}

fn picked_commit(graph: &GraphModel, oid: &str) -> PlanCommit {
    let placed = graph.index_of(oid).and_then(|index| {
        let (row, _) = graph.visible(index..index + 1).into_iter().next()?;
        Some(PlacedCommit { index, short: row.short.clone(), summary: row.summary.clone() })
    });
    PlanCommit { oid: oid.to_owned(), placed }
}

impl RepositoryView {
    pub fn open_stack_plan(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        self.open_surface(RepositorySurface::Stack, cx);
        self.stack_plan_action(StackPlanAction::Open, cx);
    }

    pub(crate) fn start_stack(&mut self, seed: PlanSeed, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return self.refuse_management(copy::STACK_PLAN_LOAD_FAILED.as_str(), cx);
        }
        self.stack_plan.seed(seed);
        self.open_stack_plan(cx);
    }

    pub(super) fn stack_plan_action(&mut self, action: StackPlanAction, cx: &mut Context<Self>) {
        let context = plan_context(&self.state, &self.graph, &self.stack, &self.stack_plan);
        let effect = self.stack_plan.apply(action, &context);
        self.handle_plan_effect(effect, cx);
        cx.notify();
    }

    fn handle_plan_effect(&mut self, effect: PlanEffect, cx: &mut Context<Self>) {
        match effect {
            PlanEffect::Unchanged => {}
            PlanEffect::Edited => self.save_plan(cx),
            PlanEffect::Load => self.load_plan(cx),
            PlanEffect::ResolveTrunk => {
                match self.repository_data().map(|data| (data.trunk.clone(), data.branches.clone()))
                {
                    Some((Listing::Listed(trunk), branches)) => {
                        if let Err(error) = self.stack_plan.opened(trunk, &branches) {
                            self.report_operation_error(copy::STACK_PLAN_LOAD_FAILED, &error, cx);
                        }
                    }
                    Some((Listing::Unavailable(error), _)) => {
                        self.stack_plan.drop_seed();
                        self.report_operation_error(copy::STACK_PLAN_LOAD_FAILED, &error, cx)
                    }
                    _ => {
                        self.stack_plan.drop_seed();
                        self.refuse_management(copy::STACK_PLAN_LOAD_FAILED.as_str(), cx)
                    }
                }
            }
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
        self.spawn_loading(copy::JOB_LOADING_STACK_PLAN, reading, cx, |view, outcome, cx| {
            match outcome {
                Ok(draft) => {
                    let effect = view.stack_plan.loaded(draft);
                    view.handle_plan_effect(effect, cx);
                }
                Err(error) => {
                    view.stack_plan.load_failed();
                    view.report_operation_error(copy::STACK_PLAN_LOAD_FAILED, &error, cx);
                }
            }
        });
    }

    fn save_plan(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.stack_plan.begin_save() else {
            return;
        };
        let saving = self.runtime.save_stack_plan(self.path.clone(), draft);
        self.spawn_tracked(
            copy::JOB_SAVING_STACK_PLAN.as_str(),
            saving,
            cx,
            |view, outcome, cx| match outcome {
                Ok(()) => match view.stack_plan.finish_save() {
                    SaveNext::Again => view.save_plan(cx),
                    SaveNext::Create => view.create_plan(cx),
                    SaveNext::Idle => {}
                },
                Err(error) => {
                    view.stack_plan.save_failed();
                    view.report_operation_error(copy::STACK_PLAN_SAVE_FAILED, &error, cx);
                }
            },
        );
    }

    fn discard_plan(&mut self, cx: &mut Context<Self>) {
        let discarding = self.runtime.discard_stack_plan(self.path.clone());
        self.spawn_tracked(
            copy::JOB_DISCARDING_STACK_PLAN.as_str(),
            discarding,
            cx,
            |view, outcome, cx| match outcome {
                Ok(_) => view.stack_plan.finish_discard(),
                Err(error) => {
                    view.report_operation_error(copy::STACK_PLAN_DISCARD_FAILED, &error, cx);
                }
            },
        );
    }

    fn create_plan(&mut self, cx: &mut Context<Self>) {
        if !self.stack_plan.begin_create() {
            return;
        }
        let creating = self.runtime.create_stack_from_plan(self.path.clone());
        self.spawn_tracked(copy::JOB_CREATING_STACK.as_str(), creating, cx, |view, outcome, cx| {
            match outcome {
                Ok(stack) => {
                    view.stack_plan.finish_create(true);
                    view.stack.preview_submission_of(stack.id.as_str().to_owned());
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
        let context = plan_context(&self.state, &self.graph, &self.stack, &self.stack_plan);
        let view = self.stack_plan.view(&context)?;
        let on_action: PlanHandler = bind(&cx.entity(), Self::stack_plan_action);
        Some(StackPlanSurface { view, on_action })
    }
}
