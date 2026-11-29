use crate::dashboard::{DashboardSnapshot, RowPhase, attention_item};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Known(usize),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DashboardSummary {
    pub total: usize,
    pub ready: usize,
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
        if self.attention == 0 && (!self.has_status || !self.valid) {
            Count::Unknown
        } else {
            Count::Known(self.attention)
        }
    }
}
