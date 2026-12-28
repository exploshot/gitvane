use std::ffi::OsStr;
use std::path::Path;

use shared_types::AgentRunId;
use shared_types::agent_runtime::{AgentWorktreeAvailability, AgentWorktreeOwnershipSnapshot};

use crate::copy;
use crate::messages::escape_control;

#[derive(Debug, Clone)]
pub struct OwnedWorktree {
    pub run_id: Option<AgentRunId>,
    pub label: String,
    pub path: String,
    pub unavailable: bool,
}

#[derive(Debug, Clone, Default)]
pub enum Worktrees {
    #[default]
    Pending,
    Available(Vec<OwnedWorktree>),
    Unavailable,
}

fn worktree_label(branch: Option<&String>, path: &str) -> String {
    let leaf = Path::new(path).file_name().and_then(OsStr::to_str);
    match branch.map(String::as_str).or(leaf) {
        Some(name) => escape_control(name),
        None => escape_control(path),
    }
}

impl Worktrees {
    pub fn apply(&mut self, ownership: AgentWorktreeOwnershipSnapshot) {
        *self = match ownership {
            AgentWorktreeOwnershipSnapshot::Available { rows } => Self::Available(
                rows.into_iter()
                    .map(|row| OwnedWorktree {
                        run_id: row.owner.map(|owner| owner.run_id),
                        unavailable: row.availability == AgentWorktreeAvailability::Unavailable,
                        label: worktree_label(
                            row.worktree.branch_name.as_ref(),
                            &row.worktree.path,
                        ),
                        path: escape_control(&copy::home_relative(&row.worktree.path)),
                    })
                    .collect(),
            ),
            AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { .. } => Self::Unavailable,
        };
    }

    pub fn load_failed(&mut self) {
        if matches!(self, Self::Pending) {
            *self = Self::Unavailable;
        }
    }
}
