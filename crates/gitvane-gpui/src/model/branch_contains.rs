use std::collections::HashSet;

use git_engine::MIN_OID_PREFIX_CHARS;
use shared_errors::{Error, Result};
use shared_types::{BranchRef, RefKind};

use super::repository::{
    LoadGate, RefSection, RefSectionKind, local_branch_row_id, remote_branch_row_id,
};

const CONTAINS_PREFIX: &str = "contains:";

pub fn contains_revision(filter: &str) -> Option<&str> {
    let revision = filter.trim().strip_prefix(CONTAINS_PREFIX)?.trim();
    (revision.len() >= MIN_OID_PREFIX_CHARS
        && revision.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then_some(revision)
}

#[derive(Debug, Default)]
pub struct ContainsFilter {
    revision: Option<String>,
    rows: Option<HashSet<String>>,
    gate: LoadGate,
}

impl ContainsFilter {
    pub fn begin(&mut self, filter: &str) -> Option<(u64, String)> {
        let revision = contains_revision(filter).map(str::to_owned);
        if revision == self.revision {
            return None;
        }
        self.rows = None;
        self.revision = revision.clone();
        let generation = self.gate.begin();
        revision.map(|revision| (generation, revision))
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<Vec<BranchRef>>) -> Option<Error> {
        if !self.gate.admits(generation) {
            return None;
        }
        match outcome {
            Ok(branches) => {
                self.rows = Some(branches.iter().filter_map(row_id).collect());
                None
            }
            Err(error) => Some(error),
        }
    }

    pub fn restrict(&self, sections: Vec<RefSection>) -> Vec<RefSection> {
        let Some(rows) = &self.rows else {
            return sections;
        };
        sections
            .into_iter()
            .filter(|section| {
                matches!(section.kind, RefSectionKind::Branches | RefSectionKind::Remotes)
            })
            .map(|mut section| {
                for group in &mut section.groups {
                    group.rows.retain(|row| rows.contains(&row.id));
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
