use shared_types::{RebaseAction, RebasePlan};
use workspace_runtime::mutations::MutationOperation;

use super::operations::{OperationPlan, OperationRefusal};
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMove {
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseRow {
    pub index: usize,
    pub short: String,
    pub label: &'static str,
    pub folds: bool,
    pub dropped: bool,
    pub can_up: bool,
    pub can_down: bool,
}

#[derive(Debug, Clone)]
pub struct RebaseDraft {
    plan: RebasePlan,
}

pub fn action_label(action: RebaseAction) -> &'static str {
    match action {
        RebaseAction::Pick => copy::REBASE_PICK,
        RebaseAction::Reword => copy::REBASE_REWORD,
        RebaseAction::Edit => copy::REBASE_EDIT,
        RebaseAction::Squash => copy::REBASE_SQUASH,
        RebaseAction::Fixup => copy::REBASE_FIXUP,
        RebaseAction::Drop => copy::REBASE_DROP,
    }
}

fn next_action(action: RebaseAction) -> RebaseAction {
    match action {
        RebaseAction::Pick | RebaseAction::Reword => RebaseAction::Edit,
        RebaseAction::Edit => RebaseAction::Squash,
        RebaseAction::Squash => RebaseAction::Fixup,
        RebaseAction::Fixup => RebaseAction::Drop,
        RebaseAction::Drop => RebaseAction::Pick,
    }
}

pub fn short_oid(oid: &str) -> String {
    oid.chars().take(theme::SHORT_SHA_LEN).collect()
}

impl RebaseDraft {
    pub fn new(plan: RebasePlan) -> Result<Self, OperationRefusal> {
        if plan.steps.is_empty() {
            return Err(OperationRefusal::EmptyRebase);
        }
        Ok(Self { plan })
    }

    pub fn rows(&self) -> Vec<RebaseRow> {
        let last = self.plan.steps.len().saturating_sub(1);
        self.plan
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| RebaseRow {
                index,
                short: short_oid(&step.commit_oid),
                label: action_label(step.action),
                folds: matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup),
                dropped: matches!(step.action, RebaseAction::Drop),
                can_up: index > 0,
                can_down: index < last,
            })
            .collect()
    }

    pub fn cycle_action(&mut self, index: usize) -> bool {
        match self.plan.steps.get_mut(index) {
            Some(step) => {
                step.action = next_action(step.action);
                true
            }
            None => false,
        }
    }

    pub fn move_step(&mut self, index: usize, direction: StepMove) -> bool {
        let target = match direction {
            StepMove::Up => index.checked_sub(1),
            StepMove::Down => index.checked_add(1),
        };
        match target {
            Some(target) if index < self.plan.steps.len() && target < self.plan.steps.len() => {
                self.plan.steps.swap(index, target);
                true
            }
            _ => false,
        }
    }

    pub fn summary(&self) -> String {
        copy::rebase_summary(self.plan.steps.len(), &short_oid(&self.plan.upstream_oid))
    }

    pub fn execute(&self) -> Result<OperationPlan, OperationRefusal> {
        let folds_first =
            self.plan.steps.first().is_some_and(|step| {
                matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup)
            });
        if folds_first {
            return Err(OperationRefusal::FirstStepFolds);
        }
        Ok(OperationPlan {
            operations: vec![MutationOperation::ExecuteRebase { plan: self.plan.clone() }],
            job: copy::JOB_REBASING,
            failure: copy::REBASE_FAILED,
        })
    }
}
