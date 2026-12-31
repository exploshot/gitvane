use super::{render_table, sanitize};
use crate::copy;
use shared_types::{
    BranchFastForwardOutcome, BranchHygieneReport, BranchHygieneVerdict, BranchRef,
    BranchRemoteContainment, RefKind,
};

const NO_UPSTREAM: &str = "-";
const LOCAL: &str = "local";
const REMOTE: &str = "remote";
const TAG: &str = "tag";
const HEAD_MARKER: &str = "*";

pub fn hygiene(report: &BranchHygieneReport) -> String {
    let rows = report
        .entries
        .iter()
        .map(|entry| {
            let verdict = match &entry.verdict {
                BranchHygieneVerdict::Fresh => "fresh",
                BranchHygieneVerdict::Landed { .. } => "landed",
                BranchHygieneVerdict::Superseded { .. } => "superseded",
                BranchHygieneVerdict::Diverged { .. } => "diverged",
                BranchHygieneVerdict::Gone { .. } => "gone",
                BranchHygieneVerdict::Unclassified { .. } => "unclassified",
            };
            let since_fork = match entry.commits_since_fork {
                Some(count) => count.to_string(),
                None => "—".to_owned(),
            };
            let worktree = if entry.worktree_paths.is_empty() {
                "-".to_owned()
            } else {
                entry
                    .worktree_paths
                    .iter()
                    .map(|path| sanitize(path))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let dirty = match entry.worktree_dirty {
                Some(true) => copy::HYGIENE_YES.as_str(),
                Some(false) => copy::HYGIENE_NO.as_str(),
                None => "-",
            };
            [
                sanitize(&entry.branch_name),
                verdict.to_owned(),
                since_fork,
                worktree,
                dirty.to_owned(),
            ]
        })
        .collect();
    let headers = [
        copy::BRANCHES_HEADER_BRANCH.as_str(),
        copy::HYGIENE_HEADER_VERDICT.as_str(),
        copy::HYGIENE_HEADER_SINCE_FORK.as_str(),
        copy::HYGIENE_HEADER_WORKTREE.as_str(),
        copy::HYGIENE_HEADER_DIRTY.as_str(),
    ];
    render_table(&copy::HYGIENE_TITLE, headers, rows)
}

pub fn containment(branches: &[BranchRemoteContainment]) -> String {
    if branches.is_empty() {
        return format!("{}\n{}\n", copy::BRANCHES_TITLE, copy::BRANCHES_NONE);
    }
    let rows = branches
        .iter()
        .map(|branch| {
            let upstream = match &branch.upstream {
                Some(upstream) => sanitize(upstream),
                None => NO_UPSTREAM.to_owned(),
            };
            let remotes = if branch.contained_in_remotes.is_empty() {
                NO_UPSTREAM.to_owned()
            } else {
                branch
                    .contained_in_remotes
                    .iter()
                    .map(|name| sanitize(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            [
                sanitize(&branch.name),
                upstream,
                branch.ahead.to_string(),
                branch.behind.to_string(),
                remotes,
            ]
        })
        .collect();
    let headers = [
        copy::BRANCHES_HEADER_BRANCH.as_str(),
        copy::BRANCHES_HEADER_UPSTREAM.as_str(),
        copy::BRANCHES_HEADER_AHEAD.as_str(),
        copy::BRANCHES_HEADER_BEHIND.as_str(),
        copy::BRANCHES_HEADER_CONTAINED.as_str(),
    ];
    render_table(&copy::BRANCHES_TITLE, headers, rows)
}

pub fn render(branches: &[BranchRef]) -> String {
    if branches.is_empty() {
        return format!("{}\n{}\n", copy::BRANCHES_TITLE, copy::BRANCHES_NONE);
    }
    let rows = ordered_by_kind(branches).into_iter().map(row).collect();
    let headers = [
        copy::BRANCHES_HEADER_KIND.as_str(),
        copy::BRANCHES_HEADER_NAME.as_str(),
        copy::BRANCHES_HEADER_TARGET.as_str(),
        copy::BRANCHES_HEADER_UPSTREAM.as_str(),
        copy::BRANCHES_HEADER_AHEAD.as_str(),
        copy::BRANCHES_HEADER_BEHIND.as_str(),
    ];
    render_table(&copy::BRANCHES_TITLE, headers, rows)
}

fn row(branch: &BranchRef) -> [String; 6] {
    let kind = match branch.kind {
        RefKind::LocalBranch => LOCAL,
        RefKind::RemoteBranch => REMOTE,
        RefKind::Tag => TAG,
    };
    let name = match branch.is_head {
        true => format!("{HEAD_MARKER}{}", branch.name),
        false => branch.name.clone(),
    };
    let upstream = match &branch.upstream {
        Some(upstream) => upstream.as_str(),
        None => NO_UPSTREAM,
    };
    [
        kind.to_owned(),
        sanitize(&name),
        sanitize(&branch.target_sha),
        sanitize(upstream),
        branch.ahead.to_string(),
        branch.behind.to_string(),
    ]
}

pub fn ordered_by_kind(branches: &[BranchRef]) -> Vec<&BranchRef> {
    let mut ordered: Vec<&BranchRef> = branches.iter().collect();
    ordered.sort_by(|left, right| {
        (kind_rank(left.kind), &left.name).cmp(&(kind_rank(right.kind), &right.name))
    });
    ordered
}

fn kind_rank(kind: RefKind) -> u8 {
    match kind {
        RefKind::LocalBranch => 0,
        RefKind::RemoteBranch => 1,
        RefKind::Tag => 2,
    }
}

pub fn created(name: &str, checked_out: bool) -> String {
    match checked_out {
        true => format!("{}\n", copy::branch_created_checked_out(sanitize(name))),
        false => format!("{}\n", copy::branch_created(sanitize(name))),
    }
}

pub fn deleted(name: &str) -> String {
    format!("{}\n", copy::branch_deleted(sanitize(name)))
}

pub fn renamed(new_name: &str) -> String {
    format!("{}\n", copy::branch_renamed(sanitize(new_name)))
}

pub fn upstream_set(name: &str) -> String {
    format!("{}\n", copy::branch_upstream_set(sanitize(name)))
}

pub fn fast_forwarded(outcome: &BranchFastForwardOutcome) -> String {
    let name = sanitize(&outcome.branch_name);
    let mut text = if outcome.up_to_date {
        format!("{}\n", copy::branch_up_to_date(name))
    } else {
        format!("{}\n", copy::branch_fast_forwarded(name, &outcome.target_oid))
    };
    for path in &outcome.unreadable_worktrees {
        text.push_str(&format!("{}\n", copy::branches_unreadable_worktree(sanitize(path))));
    }
    text
}
