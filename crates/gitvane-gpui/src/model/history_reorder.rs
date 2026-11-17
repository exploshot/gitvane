use std::collections::HashMap;

use shared_types::history_reorder::{
    HistoryReorderPreflight, HistoryReorderRefusal, HistoryReorderRowRefusal,
};
use shared_types::{RebasePlan, RebaseRecoveryEntry, RebaseRecoveryPhase};

use super::operations::{OperationPlan, OperationRefusal, OperationsModel};
use super::rebase::RebaseDraft;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDrag {
    pub sha: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderReason {
    Checking,
    Unavailable,
    NoUpstream,
    BehindUpstream,
    NoRange,
    MergeCommit,
    Published,
    Boundary,
    Recovery,
    Draft,
}

impl ReorderReason {
    pub fn line(self) -> &'static str {
        match self {
            Self::Checking => copy::HISTORY_REORDER_CHECKING,
            Self::Unavailable => copy::HISTORY_REORDER_UNAVAILABLE,
            Self::NoUpstream => copy::HISTORY_REORDER_NO_UPSTREAM,
            Self::BehindUpstream => copy::HISTORY_REORDER_BEHIND,
            Self::NoRange => copy::HISTORY_REORDER_NO_RANGE,
            Self::MergeCommit => copy::HISTORY_REORDER_MERGE_COMMIT,
            Self::Published => copy::HISTORY_REORDER_PUBLISHED,
            Self::Boundary => copy::HISTORY_REORDER_BOUNDARY,
            Self::Recovery => copy::HISTORY_REORDER_RECOVERY,
            Self::Draft => copy::HISTORY_REORDER_DRAFT,
        }
    }
}

impl From<&HistoryReorderRefusal> for ReorderReason {
    fn from(refusal: &HistoryReorderRefusal) -> Self {
        match refusal {
            HistoryReorderRefusal::NoUpstream => Self::NoUpstream,
            HistoryReorderRefusal::BehindUpstream => Self::BehindUpstream,
            HistoryReorderRefusal::NoRange => Self::NoRange,
            HistoryReorderRefusal::MergeCommit { .. } => Self::MergeCommit,
        }
    }
}

impl From<HistoryReorderRowRefusal> for ReorderReason {
    fn from(refusal: HistoryReorderRowRefusal) -> Self {
        match refusal {
            HistoryReorderRowRefusal::Published => Self::Published,
        }
    }
}

pub fn drag_line(refusal: Option<ReorderReason>) -> &'static str {
    match refusal {
        Some(reason) => reason.line(),
        None => copy::HISTORY_REORDER_DROP,
    }
}

pub fn reorder_block(operations: &OperationsModel) -> Option<ReorderReason> {
    let retained = operations.recoveries.iter().any(|entry| match entry {
        RebaseRecoveryEntry::Available(recovery) => recovery.phase != RebaseRecoveryPhase::Aborted,
        RebaseRecoveryEntry::Unavailable(_) => true,
    });
    if retained {
        Some(ReorderReason::Recovery)
    } else if operations.rebase.is_some() {
        Some(ReorderReason::Draft)
    } else {
        None
    }
}

#[derive(Debug, Default)]
enum ReorderState {
    #[default]
    Checking,
    Refused(ReorderReason),
    Ready {
        plan: RebasePlan,
        rows: HashMap<String, Option<ReorderReason>>,
    },
}

#[derive(Debug, Default)]
pub struct HistoryReorder {
    state: ReorderState,
}

impl HistoryReorder {
    pub fn checking(&mut self) {
        self.state = ReorderState::Checking;
    }

    pub fn refuse(&mut self, reason: ReorderReason) {
        self.state = ReorderState::Refused(reason);
    }

    pub fn apply(&mut self, preflight: HistoryReorderPreflight) {
        self.state = match preflight {
            HistoryReorderPreflight::Refused { reason } => {
                ReorderState::Refused(ReorderReason::from(&reason))
            }
            HistoryReorderPreflight::Reorderable { plan, rows } => ReorderState::Ready {
                plan,
                rows: rows
                    .into_iter()
                    .map(|row| (row.commit_oid, row.refusal.map(ReorderReason::from)))
                    .collect(),
            },
        };
    }

    pub fn gate(&self, block: Option<ReorderReason>) -> ReorderGate<'_> {
        ReorderGate { model: self, block }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ReorderGate<'a> {
    model: &'a HistoryReorder,
    block: Option<ReorderReason>,
}

impl ReorderGate<'_> {
    pub fn refusal(&self, sha: &str) -> Option<ReorderReason> {
        if self.block.is_some() {
            return self.block;
        }
        match &self.model.state {
            ReorderState::Checking => Some(ReorderReason::Checking),
            ReorderState::Refused(reason) => Some(*reason),
            ReorderState::Ready { rows, .. } => match rows.get(sha) {
                Some(refusal) => *refusal,
                None => Some(ReorderReason::Boundary),
            },
        }
    }

    pub fn drop_plan(
        &self,
        source: &str,
        target: &str,
    ) -> Option<Result<OperationPlan, OperationRefusal>> {
        if self.refusal(source).is_some() || self.refusal(target).is_some() {
            return None;
        }
        let ReorderState::Ready { plan, .. } = &self.model.state else {
            return None;
        };
        let position = |sha: &str| plan.steps.iter().position(|step| step.commit_oid == sha);
        let (from, to) = (position(source)?, position(target)?);
        match RebaseDraft::new(plan.clone()) {
            Ok(mut draft) => draft.reorder(from, to).then(|| draft.execute()),
            Err(refusal) => Some(Err(refusal)),
        }
    }
}
