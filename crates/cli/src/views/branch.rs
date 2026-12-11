use super::{render_table, sanitize};
use shared_types::{
    BranchFastForwardOutcome, BranchHygieneReport, BranchHygieneVerdict, BranchRef,
    BranchRemoteContainment, RefKind,
};

const TITLE: &str = "Branches";
const HEADERS: [&str; 6] = ["KIND", "NAME", "TARGET", "UPSTREAM", "AHEAD", "BEHIND"];
const CONTAINMENT_HEADERS: [&str; 5] = ["BRANCH", "UPSTREAM", "AHEAD", "BEHIND", "CONTAINED IN"];
const EMPTY: &str = "Branches\nNo branches.\n";
const NO_UPSTREAM: &str = "-";
const LOCAL: &str = "local";
const REMOTE: &str = "remote";
const TAG: &str = "tag";
const HEAD_MARKER: &str = "*";
const UNREADABLE_WORKTREE: &str = "Unreadable worktree registration";
const HYGIENE_TITLE: &str = "Branch hygiene";
const HYGIENE_HEADERS: [&str; 5] = ["BRANCH", "VERDICT", "SINCE FORK", "WORKTREE", "DIRTY"];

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
                Some(true) => "yes",
                Some(false) => "no",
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
    render_table(HYGIENE_TITLE, HYGIENE_HEADERS, rows)
}

pub fn containment(branches: &[BranchRemoteContainment]) -> String {
    if branches.is_empty() {
        return EMPTY.to_owned();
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
    render_table(TITLE, CONTAINMENT_HEADERS, rows)
}

pub fn render(branches: &[BranchRef]) -> String {
    if branches.is_empty() {
        return EMPTY.to_owned();
    }
    let rows = ordered_by_kind(branches).into_iter().map(row).collect();
    render_table(TITLE, HEADERS, rows)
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
        true => format!("Created and checked out branch {}\n", sanitize(name)),
        false => format!("Created branch {}\n", sanitize(name)),
    }
}

pub fn deleted(name: &str) -> String {
    format!("Deleted branch {}\n", sanitize(name))
}

pub fn renamed(new_name: &str) -> String {
    format!("Renamed branch to {}\n", sanitize(new_name))
}

pub fn upstream_set(name: &str) -> String {
    format!("Set upstream for branch {}\n", sanitize(name))
}

pub fn fast_forwarded(outcome: &BranchFastForwardOutcome) -> String {
    let mut text = if outcome.up_to_date {
        format!("Branch {} is up to date\n", sanitize(&outcome.branch_name))
    } else {
        format!(
            "Fast-forwarded branch {} to {}\n",
            sanitize(&outcome.branch_name),
            outcome.target_oid
        )
    };
    for path in &outcome.unreadable_worktrees {
        text.push_str(&format!("{UNREADABLE_WORKTREE} {}\n", sanitize(path)));
    }
    text
}
