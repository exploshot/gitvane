use std::collections::HashSet;

use git_engine::MIN_OID_PREFIX_CHARS;
use shared_errors::{Error, Result};
use shared_types::{BranchRef, RefKind};

use super::repository::{
    LoadGate, RefSection, RefSectionKind, local_branch_row_id, remote_branch_row_id,
};

const CONTAINS_PREFIX: &str = "contains:";
pub const BRANCH_CONTAINS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

pub fn contains_revision(filter: &str) -> Option<&str> {
    let revision = filter.trim().strip_prefix(CONTAINS_PREFIX)?.trim();
    (revision.len() >= MIN_OID_PREFIX_CHARS
        && revision.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then_some(revision)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ContainsState {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Default)]
pub struct ContainsFilter {
    revision: Option<String>,
    rows: HashSet<String>,
    state: ContainsState,
    gate: LoadGate,
}

impl ContainsFilter {
    pub fn begin(&mut self, filter: &str) -> Option<(u64, String)> {
        let revision = contains_revision(filter).map(str::to_owned);
        if revision == self.revision && self.state != ContainsState::Failed {
            return None;
        }
        self.rows.clear();
        self.state = if revision.is_some() { ContainsState::Loading } else { ContainsState::Idle };
        self.revision = revision.clone();
        let generation = self.gate.begin();
        revision.map(|revision| (generation, revision))
    }

    pub fn refresh(&mut self) -> Option<(u64, String)> {
        let revision = self.revision.clone()?;
        Some((self.gate.begin(), revision))
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<Vec<BranchRef>>) -> Option<Error> {
        if !self.gate.admits(generation) {
            return None;
        }
        match outcome {
            Ok(branches) => {
                self.rows = branches.iter().filter_map(row_id).collect();
                self.state = ContainsState::Ready;
                None
            }
            Err(error) => {
                self.rows.clear();
                self.state = ContainsState::Failed;
                Some(error)
            }
        }
    }

    pub fn restrict(&self, sections: Vec<RefSection>) -> Vec<RefSection> {
        match self.state {
            ContainsState::Idle => return sections,
            ContainsState::Loading | ContainsState::Failed => return Vec::new(),
            ContainsState::Ready => {}
        }
        sections
            .into_iter()
            .filter(|section| {
                matches!(section.kind, RefSectionKind::Branches | RefSectionKind::Remotes)
            })
            .map(|mut section| {
                for group in &mut section.groups {
                    group.rows.retain(|row| self.rows.contains(&row.id));
                }
                section.groups.retain(|group| !group.rows.is_empty());
                section
            })
            .filter(|section| section.row_count() > 0)
            .collect()
    }
}

fn row_id(branch: &BranchRef) -> Option<String> {
    match branch.kind {
        RefKind::LocalBranch => Some(local_branch_row_id(&branch.full_name)),
        RefKind::RemoteBranch => Some(remote_branch_row_id(&branch.full_name)),
        _ => None,
    }
}
