use shared_types::{BranchRef, CommitNode, RefKind};

const BRANCH_REF_PREFIX: &str = "refs/heads/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptedWrite {
    Commit { branch: String, head: String, amend: bool, summary: String },
    Push { tracking_ref: String, tip: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    Arrived,
    Missing,
    Unclear,
}

impl InterruptedWrite {
    pub fn commit(
        branches: &[BranchRef],
        branch: Option<&str>,
        amend: bool,
        summary: &str,
    ) -> Option<Self> {
        let current = local_branch(branches, branch?)?;
        Some(Self::Commit {
            branch: current.name.clone(),
            head: current.target_sha.clone(),
            amend,
            summary: summary.trim().to_owned(),
        })
    }

    pub fn push(
        branches: &[BranchRef],
        branch: Option<&str>,
        remote: &str,
        destination: &str,
    ) -> Option<Self> {
        let destination = destination.trim_start_matches(BRANCH_REF_PREFIX);
        Some(Self::Push {
            tracking_ref: format!("refs/remotes/{remote}/{destination}"),
            tip: local_branch(branches, branch?)?.target_sha.clone(),
        })
    }

    pub fn settle<'a>(
        &self,
        branches: &[BranchRef],
        read_commit: impl FnOnce(&str) -> Option<&'a CommitNode>,
    ) -> Option<Settlement> {
        match self {
            Self::Commit { branch, head, amend, summary } => {
                let Some(current) = local_branch(branches, branch) else {
                    return Some(Settlement::Unclear);
                };
                if &current.target_sha == head {
                    return Some(Settlement::Missing);
                }
                let commit = read_commit(&current.target_sha)?;
                let ours =
                    &commit.summary == summary && (*amend || commit.parents.first() == Some(head));
                Some(if ours { Settlement::Arrived } else { Settlement::Unclear })
            }
            Self::Push { tracking_ref, tip } => {
                let arrived = branches
                    .iter()
                    .any(|known| &known.full_name == tracking_ref && &known.target_sha == tip);
                Some(if arrived { Settlement::Arrived } else { Settlement::Missing })
            }
        }
    }
}

fn local_branch<'a>(branches: &'a [BranchRef], name: &str) -> Option<&'a BranchRef> {
    branches.iter().find(|known| known.kind == RefKind::LocalBranch && known.name == name)
}
