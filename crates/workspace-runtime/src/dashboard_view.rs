use std::collections::HashSet;

use crate::dashboard::{
    AttentionGroup, DashboardRow, DashboardSnapshot, RowPhase, attention_groups, attention_item,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ViewFilter {
    #[default]
    Repositories,
    Attention,
    AwaitingReview,
    Authored,
}

impl ViewFilter {
    pub const ALL: [ViewFilter; 4] =
        [Self::Repositories, Self::Attention, Self::AwaitingReview, Self::Authored];

    pub fn narrows_repositories(self) -> bool {
        matches!(self, Self::Attention)
    }

    pub fn rows(self, snapshot: &DashboardSnapshot) -> Vec<&DashboardRow> {
        snapshot
            .rows
            .iter()
            .filter(|row| !self.narrows_repositories() || attention_item(row).is_some())
            .collect()
    }

    pub fn groups(self, snapshot: &DashboardSnapshot) -> Vec<AttentionGroup> {
        let visible: HashSet<&str> = self.rows(snapshot).iter().map(|row| row.path()).collect();
        attention_groups(&snapshot.rows)
            .into_iter()
            .map(|group| AttentionGroup {
                kind: group.kind,
                items: group
                    .items
                    .into_iter()
                    .filter(|item| visible.contains(item.path.as_str()))
                    .collect(),
            })
            .filter(|group| !group.items.is_empty())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Known(usize),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionCoverage {
    Refreshing,
    Complete { total: usize },
    Partial { checked: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DashboardSummary {
    pub total: usize,
    pub ready: usize,
    pub unavailable: usize,
    pub attention: usize,
    pub valid: bool,
    pub has_status: bool,
    pub refreshing: bool,
}

impl DashboardSummary {
    pub fn from_snapshot(snapshot: &DashboardSnapshot) -> Self {
        let total = snapshot.rows.len();
        let ready = snapshot.rows.iter().filter(|row| row.state.phase() == RowPhase::Ready).count();
        Self {
            total,
            ready,
            unavailable: total - ready,
            attention: snapshot.rows.iter().filter(|row| attention_item(row).is_some()).count(),
            valid: snapshot.valid(),
            has_status: snapshot.rows.iter().any(|row| row.summary().is_some()),
            refreshing: snapshot.refreshing,
        }
    }

    pub fn repositories(&self) -> Count {
        if self.refreshing && self.ready == 0 { Count::Unknown } else { Count::Known(self.total) }
    }

    pub fn attention_count(&self) -> Count {
        if !self.has_status || (self.attention == 0 && !self.valid) {
            Count::Unknown
        } else {
            Count::Known(self.attention)
        }
    }

    pub fn attention_coverage(&self) -> AttentionCoverage {
        if self.refreshing {
            AttentionCoverage::Refreshing
        } else if self.valid {
            AttentionCoverage::Complete { total: self.total }
        } else {
            AttentionCoverage::Partial { checked: self.total - self.unavailable }
        }
    }

    pub fn selectable(&self, filter: ViewFilter) -> bool {
        match filter {
            ViewFilter::Repositories => self.total > 0,
            ViewFilter::Attention => self.attention > 0,
            ViewFilter::AwaitingReview | ViewFilter::Authored => true,
        }
    }
}
