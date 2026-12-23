use std::collections::HashMap;

use shared_types::{RebaseAction, RebasePlan};
use workspace_runtime::mutations::MutationOperation;

use super::graph::timestamp_label;
use super::operations::{OperationPlan, OperationRefusal};
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMove {
    Up,
    Down,
}

pub const REBASE_STEP_PAGE_SIZE: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundsField {
    Upstream,
    Head,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageMove {
    Previous,
    Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebaseDrag {
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebasePreviewRow {
    pub label: &'static str,
    pub short: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseRow {
    pub index: usize,
    pub short: String,
    pub subject: Option<String>,
    pub preview: String,
    pub author: Option<String>,
    pub when: Option<String>,
    pub selected: bool,
    pub label: &'static str,
    pub folds: bool,
    pub dropped: bool,
    pub message: Option<String>,
    pub editing: bool,
    pub menu_open: bool,
    pub can_up: bool,
    pub can_down: bool,
}

#[derive(Debug, Clone)]
struct StepLabel {
    subject: Option<String>,
    date: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RebaseDraft {
    pub remote_rewrite: Option<shared_types::RemoteRewrite>,
    pub remote_rewrite_unknown: bool,
    plan: RebasePlan,
    labels: HashMap<String, StepLabel>,
    editing: Option<usize>,
    menu: Option<usize>,
    selected: Option<usize>,
    page: usize,
    upstream_text: String,
    head_text: String,
    bounds_editing: Option<BoundsField>,
    dirty: bool,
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

pub const REBASE_ACTIONS: [RebaseAction; 6] = [
    RebaseAction::Pick,
    RebaseAction::Reword,
    RebaseAction::Edit,
    RebaseAction::Squash,
    RebaseAction::Fixup,
    RebaseAction::Drop,
];

pub fn short_oid(oid: &str) -> String {
    oid.chars().take(theme::SHORT_SHA_LEN).collect()
}

impl RebaseDraft {
    pub fn new(plan: RebasePlan) -> Result<Self, OperationRefusal> {
        if plan.steps.is_empty() {
            return Err(OperationRefusal::EmptyRebase);
        }
        let labels = plan
            .steps
            .iter()
            .map(|step| {
                step.timestamp
                    .map(|timestamp| timestamp_label(timestamp, step.offset_minutes))
                    .transpose()
                    .map(|date| {
                        (step.commit_oid.clone(), StepLabel { subject: step.message.clone(), date })
                    })
            })
            .collect::<Result<_, _>>()
            .map_err(|_| OperationRefusal::InvalidRebaseDate)?;
        let upstream_text = plan.upstream_oid.clone();
        let head_text = plan.head_oid.clone();
        Ok(Self {
            remote_rewrite: None,
            remote_rewrite_unknown: false,
            plan,
            labels,
            editing: None,
            menu: None,
            selected: None,
            page: 0,
            upstream_text,
            head_text,
            bounds_editing: None,
            dirty: false,
        })
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn page_count(&self) -> usize {
        self.plan.steps.len().div_ceil(REBASE_STEP_PAGE_SIZE)
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn move_page(&mut self, direction: PageMove) -> bool {
        let target = match direction {
            PageMove::Previous => self.page.checked_sub(1),
            PageMove::Next => self.page.checked_add(1).filter(|next| *next < self.page_count()),
        };
        match target {
            Some(page) => {
                self.page = page;
                self.editing = None;
                self.menu = None;
                self.selected = None;
                true
            }
            None => false,
        }
    }

    pub fn bounds_text(&self, field: BoundsField) -> &str {
        match field {
            BoundsField::Upstream => &self.upstream_text,
            BoundsField::Head => &self.head_text,
        }
    }

    pub fn bounds_editing(&self) -> Option<BoundsField> {
        self.bounds_editing
    }

    pub fn begin_bounds_edit(&mut self, field: BoundsField) {
        self.editing = None;
        self.bounds_editing = Some(field);
    }

    pub fn reanchor_bounds(&mut self) {
        self.upstream_text.clone_from(&self.plan.upstream_oid);
        self.head_text.clone_from(&self.plan.head_oid);
        self.bounds_editing = None;
    }

    pub fn bounds(&self) -> Result<(String, String), OperationRefusal> {
        let upstream = self.upstream_text.trim();
        let head = self.head_text.trim();
        if upstream.is_empty() || head.is_empty() {
            return Err(OperationRefusal::EmptyRebaseBounds);
        }
        Ok((upstream.to_owned(), head.to_owned()))
    }

    pub fn preview(&self) -> Vec<RebasePreviewRow> {
        let mut rows: Vec<RebasePreviewRow> = self
            .plan
            .steps
            .iter()
            .filter(|step| {
                !matches!(
                    step.action,
                    RebaseAction::Drop | RebaseAction::Squash | RebaseAction::Fixup
                )
            })
            .map(|step| {
                let short = short_oid(&step.commit_oid);
                let reworded = step.message.clone().filter(|_| step.action == RebaseAction::Reword);
                let subject = reworded.or_else(|| {
                    self.labels.get(&step.commit_oid).and_then(|label| label.subject.clone())
                });
                let message = match subject {
                    Some(subject) => subject,
                    None => short.clone(),
                };
                RebasePreviewRow { label: action_label(step.action), short, message }
            })
            .collect();
        rows.reverse();
        rows
    }

    pub fn rows(&self) -> Vec<RebaseRow> {
        let last = self.plan.steps.len().saturating_sub(1);
        self.plan
            .steps
            .iter()
            .enumerate()
            .skip(self.page * REBASE_STEP_PAGE_SIZE)
            .take(REBASE_STEP_PAGE_SIZE)
            .map(|(index, step)| {
                let short = short_oid(&step.commit_oid);
                let subject =
                    self.labels.get(&step.commit_oid).and_then(|label| label.subject.clone());
                let preview = match &subject {
                    Some(subject) => subject.clone(),
                    None => short.clone(),
                };
                RebaseRow {
                    index,
                    short,
                    subject,
                    preview,
                    author: step.author.clone(),
                    when: self.labels.get(&step.commit_oid).and_then(|label| label.date.clone()),
                    selected: self.selected == Some(index),
                    label: action_label(step.action),
                    folds: matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup),
                    dropped: matches!(step.action, RebaseAction::Drop),
                    message: step.message.clone().filter(|_| step.action == RebaseAction::Reword),
                    editing: self.editing == Some(index),
                    menu_open: self.menu == Some(index),
                    can_up: index > 0,
                    can_down: index < last,
                }
            })
            .collect()
    }

    pub fn toggle_menu(&mut self, index: usize) {
        self.menu = if self.menu == Some(index) { None } else { Some(index) };
    }

    pub fn open_menu(&self) -> Option<usize> {
        self.menu
    }

    pub fn set_action(&mut self, index: usize, action: RebaseAction) -> bool {
        self.menu = None;
        let Some(step) = self.plan.steps.get_mut(index) else {
            return false;
        };
        self.dirty = true;
        step.action = action;
        if step.action == RebaseAction::Reword {
            step.message.get_or_insert_with(String::new);
        } else {
            step.message =
                self.labels.get(&step.commit_oid).and_then(|label| label.subject.clone());
            if self.editing == Some(index) {
                self.editing = None;
            }
        }
        true
    }

    pub fn move_step(&mut self, index: usize, direction: StepMove) -> bool {
        match direction {
            StepMove::Up => index.checked_sub(1),
            StepMove::Down => index.checked_add(1),
        }
        .is_some_and(|target| self.reorder(index, target))
    }

    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        let len = self.plan.steps.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        self.dirty = true;
        let step = self.plan.steps.remove(from);
        self.plan.steps.insert(to, step);
        self.editing = None;
        self.menu = None;
        self.page = to / REBASE_STEP_PAGE_SIZE;
        self.selected = self.selected.map(|selected| {
            if selected == from {
                to
            } else if from < to && selected > from && selected <= to {
                selected - 1
            } else if from > to && selected >= to && selected < from {
                selected + 1
            } else {
                selected
            }
        });
        true
    }

    pub fn select_step(&mut self, index: usize) {
        if index < self.plan.steps.len() {
            self.selected = Some(index);
        }
    }

    pub fn move_selected(&mut self, direction: StepMove) -> bool {
        if self.editing.is_some() {
            return false;
        }
        self.selected.is_some_and(|index| self.move_step(index, direction))
    }

    pub fn begin_edit(&mut self, index: usize) -> bool {
        let rewords = self
            .plan
            .steps
            .get(index)
            .is_some_and(|step| matches!(step.action, RebaseAction::Reword));
        if rewords {
            self.editing = Some(index);
            self.bounds_editing = None;
        }
        rewords
    }

    pub fn set_editing_text(&mut self, text: String) -> bool {
        match self.bounds_editing {
            Some(BoundsField::Upstream) => {
                self.upstream_text = text;
                return true;
            }
            Some(BoundsField::Head) => {
                self.head_text = text;
                return true;
            }
            None => {}
        }
        let step = self.editing.and_then(|index| self.plan.steps.get_mut(index));
        match step {
            Some(step) => {
                step.message = Some(text);
                self.dirty = true;
                true
            }
            None => false,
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
        if self.upstream_text.trim() != self.plan.upstream_oid
            || self.head_text.trim() != self.plan.head_oid
        {
            return Err(OperationRefusal::StaleRebaseBounds);
        }
        let blank_reword = self.plan.steps.iter().any(|step| {
            step.action == RebaseAction::Reword
                && step.message.as_deref().is_none_or(|message| message.trim().is_empty())
        });
        if blank_reword {
            return Err(OperationRefusal::BlankRewordMessage);
        }
        Ok(OperationPlan {
            operations: vec![MutationOperation::ExecuteRebase { plan: self.plan.clone() }],
            job: copy::JOB_REBASING,
            failure: copy::REBASE_FAILED,
            checkout: false,
        })
    }
}
