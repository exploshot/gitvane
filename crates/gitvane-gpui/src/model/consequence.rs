use std::time::SystemTime;
use texts::Caption;
use texts::consequence::{
    branches_above, losses, remote_rewrite, remote_rewrite_summary, signature_loss,
};

use gpui::SharedString;
use shared_types::{ConsequenceBlocker, OperationConsequence};

use super::rebase::short_oid;
use super::times::epoch_seconds;
use crate::copy;

#[derive(Debug, Clone)]
pub enum ConsequenceRead {
    Pending { checks_remote: bool },
    Ready(Box<OperationConsequence>),
    Failed { checks_remote: bool },
    Checking,
    Unchecked,
}

impl ConsequenceRead {
    pub fn or_unchecked(self) -> Self {
        match self {
            Self::Failed { .. } => Self::Unchecked,
            read => read,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashDropPrompt {
    pub row: String,
    pub oid: String,
    pub check: ConsequenceView,
}

impl StashDropPrompt {
    pub fn checking(row: &str, oid: String) -> Self {
        let check = ConsequenceView::of(&ConsequenceRead::Checking);
        Self { row: row.to_owned(), oid, check }
    }

    pub fn answer(&mut self, oid: &str, read: ConsequenceRead) {
        if self.oid == oid {
            self.check = ConsequenceView::of(&read.or_unchecked());
        }
    }

    pub fn detail(&self) -> SharedString {
        self.check.lines.join(" ").into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsequenceView {
    pub lines: Vec<SharedString>,
    pub blockers: Vec<SharedString>,
    pub confirmable: bool,
    pub prefer_revert: bool,
    pub rewrites_published: bool,
    pub reserves_space: bool,
    pub listed: Vec<SharedString>,
}

impl ConsequenceView {
    pub fn none() -> Self {
        Self {
            lines: Vec::new(),
            blockers: Vec::new(),
            confirmable: true,
            prefer_revert: false,
            rewrites_published: false,
            reserves_space: false,
            listed: Vec::new(),
        }
    }

    pub fn listing(mut self, paths: &[String]) -> Self {
        self.lines.retain(|line| {
            !line.starts_with(copy::CONSEQUENCE_DISCARDED_PATHS.as_str())
                && !paths.iter().any(|path| line.as_ref() == path)
        });
        self.listed = paths.iter().cloned().map(Into::into).collect();
        self
    }

    pub fn unconfirmed() -> Self {
        Self { confirmable: false, reserves_space: true, ..Self::none() }
    }

    fn pending_line(line: impl Into<Caption>) -> Self {
        let line: Caption = line.into();
        Self { lines: vec![line.into()], reserves_space: true, ..Self::none() }
    }

    pub fn with_branch_protection(mut self, protected: Option<bool>) -> Self {
        self.prefer_revert |= self.rewrites_published && protected == Some(true);
        self
    }

    pub fn of(read: &ConsequenceRead) -> Self {
        match read {
            ConsequenceRead::Pending { checks_remote: false }
            | ConsequenceRead::Failed { checks_remote: false } => Self::unconfirmed(),
            ConsequenceRead::Pending { checks_remote: true } => Self {
                lines: vec![copy::REMOTE_CHECK_PENDING.into()],
                reserves_space: true,
                ..Self::none()
            },
            ConsequenceRead::Failed { checks_remote: true } => Self {
                lines: vec![copy::REMOTE_CHECK_UNKNOWN.into()],
                reserves_space: true,
                ..Self::none()
            },
            ConsequenceRead::Checking => {
                Self { confirmable: false, ..Self::pending_line(copy::LOSS_CHECK_PENDING) }
            }
            ConsequenceRead::Unchecked => {
                Self::pending_line(copy::COMMON_WHAT_WOULD_BE_LOST_COULD_NOT)
            }
            ConsequenceRead::Ready(consequence) => Self {
                prefer_revert: consequence.remote_rewrite.as_ref().is_some_and(|warning| {
                    warning.touches_default_branch == Some(true) && warning.published_commits > 0
                }),
                rewrites_published: consequence
                    .remote_rewrite
                    .as_ref()
                    .is_some_and(|warning| warning.published_commits > 0),
                lines: consequence_lines(consequence),
                blockers: consequence
                    .blockers
                    .iter()
                    .map(blocker_sentence)
                    .map(Into::into)
                    .collect(),
                confirmable: consequence.blockers.is_empty(),
                reserves_space: true,
                listed: Vec::new(),
            },
        }
    }
}

fn consequence_lines(consequence: &OperationConsequence) -> Vec<SharedString> {
    let commits = consequence
        .discarded_commits
        .iter()
        .map(|commit| copy::consequence_commit(&short_oid(&commit.sha), &commit.summary))
        .collect::<Vec<_>>();
    let sections = [
        (copy::CONSEQUENCE_DISCARDED_COMMITS, commits),
        (copy::CONSEQUENCE_DELETED_REFS, consequence.deleted_refs.clone()),
        (copy::CONSEQUENCE_DISCARDED_PATHS, consequence.discarded_paths.clone()),
        (copy::CONSEQUENCE_CHANGED_PATHS, consequence.changed_paths.clone()),
        (copy::CONSEQUENCE_REMOVED_WORKTREES, consequence.removed_worktree_paths.clone()),
    ];
    consequence
        .remote_rewrite
        .as_ref()
        .and_then(|warning| remote_rewrite(warning, epoch_seconds(SystemTime::now())))
        .into_iter()
        .chain(signature_loss(consequence.signatures))
        .chain(losses(consequence))
        .chain(branches_above(&consequence.branches_above))
        .chain(sections.into_iter().filter(|(_, entries)| !entries.is_empty()).flat_map(
            |(label, entries)| {
                std::iter::once(copy::consequence_heading(label.as_str(), entries.len()))
                    .chain(entries)
            },
        ))
        .chain(consequence.truncated.then(|| copy::CONSEQUENCE_TRUNCATED.to_owned()))
        .map(Into::into)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRewriteNote {
    pub summary: SharedString,
    pub full: SharedString,
}

impl RemoteRewriteNote {
    fn same(text: impl Into<Caption>) -> Self {
        let text: Caption = text.into();
        Self { summary: text.into(), full: text.into() }
    }

    pub fn of(read: &ConsequenceRead) -> Option<Self> {
        match read {
            ConsequenceRead::Pending { checks_remote: false }
            | ConsequenceRead::Failed { checks_remote: false }
            | ConsequenceRead::Checking
            | ConsequenceRead::Unchecked => None,
            ConsequenceRead::Pending { checks_remote: true } => {
                Some(Self::same(copy::REMOTE_CHECK_PENDING))
            }
            ConsequenceRead::Failed { checks_remote: true } => {
                Some(Self::same(copy::REMOTE_CHECK_UNKNOWN))
            }
            ConsequenceRead::Ready(consequence) => {
                let now = epoch_seconds(SystemTime::now());
                let published = consequence.remote_rewrite.as_ref().and_then(|warning| {
                    remote_rewrite_summary(warning, now).zip(remote_rewrite(warning, now))
                });
                let above = branches_above(&consequence.branches_above);
                let lines = signature_loss(consequence.signatures).into_iter().chain(above);
                let (summary, full): (Vec<_>, Vec<_>) =
                    published.into_iter().chain(lines.map(|line| (line.clone(), line))).unzip();
                (!full.is_empty()).then(|| Self {
                    summary: summary.join(" ").into(),
                    full: full.join(" ").into(),
                })
            }
        }
    }
}

fn blocker_sentence(blocker: &ConsequenceBlocker) -> String {
    match blocker {
        ConsequenceBlocker::BranchCheckedOutElsewhere { worktree_path } => {
            copy::blocker_checked_out_elsewhere(worktree_path)
        }
        ConsequenceBlocker::WorktreeIsCurrent => copy::BLOCKER_WORKTREE_IS_CURRENT.to_owned(),
        ConsequenceBlocker::WorktreeLocked => copy::BLOCKER_WORKTREE_LOCKED.to_owned(),
        ConsequenceBlocker::BranchUnmerged { branch_name, checked_ref } => {
            copy::blocker_unmerged(branch_name, checked_ref)
        }
        ConsequenceBlocker::BranchMergeUnknown { branch_name } => {
            copy::blocker_merge_unknown(branch_name)
        }
        ConsequenceBlocker::DirtyWorktree => copy::BLOCKER_DIRTY_WORKTREE.to_owned(),
        ConsequenceBlocker::NestedRepository { path, reason } => {
            copy::blocker_nested_repository(path, reason)
        }
        ConsequenceBlocker::CommitOutsideRewritableRange { commit_oid } => {
            copy::blocker_outside_rewritable_range(short_oid(commit_oid))
        }
        ConsequenceBlocker::MergeCommitUnsupported { commit_oid } => {
            copy::blocker_merge_commit(short_oid(commit_oid))
        }
    }
}
