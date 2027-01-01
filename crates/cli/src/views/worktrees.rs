use super::{render_table, sanitize, shell_quote};
use crate::copy;
use shared_types::{MergeCleanupRecoveryOutcome, StagedPathStatus, Worktree, WorktreeState};
use workspace_runtime::worktree_overview::WorktreeOverview;

const NO_STATUS: &str = "-";

fn none() -> String {
    format!("{}\n{}\n", copy::WORKTREES_TITLE, copy::WORKTREES_NONE)
}

fn headers() -> [&'static str; 4] {
    [
        copy::WORKTREES_HEADER_BRANCH.as_str(),
        copy::WORKTREES_HEADER_HEAD.as_str(),
        copy::WORKTREES_HEADER_STATUS.as_str(),
        copy::WORKTREES_HEADER_PATH.as_str(),
    ]
}

pub fn render(worktrees: &[Worktree]) -> String {
    let Some((first, rest)) = worktrees.split_first() else {
        return none();
    };
    let mut ordered: Vec<_> = rest.iter().collect();
    ordered.sort_by(|left, right| {
        (&left.branch_name, &left.path).cmp(&(&right.branch_name, &right.path))
    });
    ordered.insert(0, first);
    let rows = ordered.into_iter().map(row).collect();
    render_table(&copy::WORKTREES_TITLE, headers(), rows)
}

pub fn overview(entries: &[WorktreeOverview]) -> String {
    if entries.is_empty() {
        return none();
    }
    let rows = entries
        .iter()
        .map(|entry| {
            let branch = match &entry.branch_name {
                Some(branch) => branch.as_str(),
                None => copy::WORKTREES_NO_BRANCH.as_str(),
            };
            let dirty = match entry.dirty {
                Some(true) => copy::WORKTREES_DIRTY.as_str(),
                Some(false) => copy::WORKTREES_CLEAN.as_str(),
                None => NO_STATUS,
            };
            let divergence = match (entry.ahead, entry.behind) {
                (Some(ahead), Some(behind)) => format!("+{ahead}/-{behind}"),
                _ => NO_STATUS.to_owned(),
            };
            let agent = match &entry.agent {
                Some(lease) => sanitize(&lease.owner),
                None => NO_STATUS.to_owned(),
            };
            [sanitize(branch), dirty.to_owned(), divergence, agent, sanitize(&entry.path)]
        })
        .collect();
    let headers = [
        copy::WORKTREES_HEADER_BRANCH.as_str(),
        copy::WORKTREES_HEADER_STATE.as_str(),
        copy::WORKTREES_HEADER_UPSTREAM.as_str(),
        copy::WORKTREES_HEADER_AGENT.as_str(),
        copy::WORKTREES_HEADER_PATH.as_str(),
    ];
    render_table(&copy::WORKTREES_TITLE, headers, rows)
}

pub fn render_state(state: &WorktreeState) -> String {
    render_table(&copy::WORKTREES_TITLE, headers(), vec![row(&state.worktree)])
}

pub fn recovery(outcomes: &[MergeCleanupRecoveryOutcome]) -> String {
    recovery_hinting(outcomes, &[])
}

pub fn recovery_hinting(
    outcomes: &[MergeCleanupRecoveryOutcome],
    suppressed_command: &[&str],
) -> String {
    let mut text = String::new();
    for outcome in outcomes {
        let label = match outcome.status {
            StagedPathStatus::Completed => {
                copy::worktrees_cleanup_completed(sanitize(&outcome.path))
            }
            StagedPathStatus::RequiresAttention => {
                copy::worktrees_cleanup_attention(sanitize(&outcome.path))
            }
        };
        text.push_str(&label);
        if let Some(code) = &outcome.error_code {
            text.push_str(&format!(": {}", sanitize(code)));
        }
        if let Some(detail) = &outcome.detail {
            text.push_str(&format!(": {}", sanitize(detail)));
        }
        text.push('\n');
        let repeats_running_command = !suppressed_command.is_empty()
            && outcome.recovery_command.len() >= suppressed_command.len()
            && outcome.recovery_command
                [outcome.recovery_command.len() - suppressed_command.len()..]
                .iter()
                .zip(suppressed_command)
                .all(|(argument, suppressed)| argument == suppressed);
        if !outcome.recovery_command.is_empty() && !repeats_running_command {
            let command = outcome
                .recovery_command
                .iter()
                .map(|argument| shell_quote(&sanitize(argument)))
                .collect::<Vec<_>>()
                .join(" ");
            text.push_str(&format!("{}\n", copy::worktrees_recovery_command(command)));
        }
    }
    text
}

fn row(worktree: &Worktree) -> [String; 4] {
    let branch = match &worktree.branch_name {
        Some(branch) => branch.as_str(),
        None => copy::WORKTREES_NO_BRANCH.as_str(),
    };
    let head = match &worktree.head_oid {
        Some(head) => head.as_str(),
        None => copy::WORKTREES_NO_HEAD.as_str(),
    };
    let lock_status = match &worktree.lock_reason {
        Some(reason) => {
            let reason: String =
                reason.chars().filter(|character| !character.is_control()).collect();
            copy::worktrees_locked_reason(sanitize(&reason))
        }
        None => copy::WORKTREES_LOCKED.to_owned(),
    };
    let mut flags = Vec::new();
    if worktree.locked {
        flags.push(lock_status);
    }
    if worktree.prunable {
        flags.push(copy::WORKTREES_PRUNABLE.to_owned());
    }
    if let Some(reason) = worktree.unavailable_reason {
        flags.push(texts::errors::shown_reason(reason));
    }
    let status = if flags.is_empty() { NO_STATUS.to_owned() } else { flags.join(", ") };
    [sanitize(branch), sanitize(head), status, sanitize(&worktree.path)]
}
