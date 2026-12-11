use super::{render_table, sanitize, shell_quote};
use shared_types::{MergeCleanupRecoveryOutcome, StagedPathStatus, Worktree, WorktreeState};
use workspace_runtime::worktree_overview::WorktreeOverview;

const TITLE: &str = "Worktrees";
const HEADERS: [&str; 4] = ["BRANCH", "HEAD", "STATUS", "PATH"];
const OVERVIEW_HEADERS: [&str; 5] = ["BRANCH", "STATE", "UPSTREAM", "AGENT", "PATH"];
const DIRTY: &str = "dirty";
const CLEAN: &str = "clean";
const NO_BRANCH: &str = "(no branch)";
const NO_HEAD: &str = "(none)";
const EMPTY: &str = "Worktrees\nNo worktrees.\n";
const NO_STATUS: &str = "-";
const LOCKED: &str = "locked";
const PRUNABLE: &str = "prunable";
const CLEANUP_COMPLETED: &str = "Completed merge cleanup";
const CLEANUP_REQUIRES_ATTENTION: &str = "Merge cleanup requires attention";
const RECOVERY_COMMAND: &str = "Recovery command";

pub fn render(worktrees: &[Worktree]) -> String {
    let Some((first, rest)) = worktrees.split_first() else {
        return EMPTY.to_owned();
    };
    let mut ordered: Vec<_> = rest.iter().collect();
    ordered.sort_by(|left, right| {
        (&left.branch_name, &left.path).cmp(&(&right.branch_name, &right.path))
    });
    ordered.insert(0, first);
    let rows = ordered.into_iter().map(row).collect();
    render_table(TITLE, HEADERS, rows)
}

pub fn overview(entries: &[WorktreeOverview]) -> String {
    if entries.is_empty() {
        return EMPTY.to_owned();
    }
    let rows = entries
        .iter()
        .map(|entry| {
            let branch = match &entry.branch_name {
                Some(branch) => branch.as_str(),
                None => NO_BRANCH,
            };
            let dirty = match entry.dirty {
                Some(true) => DIRTY,
                Some(false) => CLEAN,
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
    render_table(TITLE, OVERVIEW_HEADERS, rows)
}

pub fn render_state(state: &WorktreeState) -> String {
    render_table(TITLE, HEADERS, vec![row(&state.worktree)])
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
            StagedPathStatus::Completed => CLEANUP_COMPLETED,
            StagedPathStatus::RequiresAttention => CLEANUP_REQUIRES_ATTENTION,
        };
        text.push_str(&format!("{label} {}", sanitize(&outcome.path)));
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
            text.push_str(&format!("{RECOVERY_COMMAND}: {command}\n"));
        }
    }
    text
}

fn row(worktree: &Worktree) -> [String; 4] {
    let branch = match &worktree.branch_name {
        Some(branch) => branch.as_str(),
        None => NO_BRANCH,
    };
    let head = match &worktree.head_oid {
        Some(head) => head.as_str(),
        None => NO_HEAD,
    };
    let lock_status = match &worktree.lock_reason {
        Some(reason) => {
            let reason: String =
                reason.chars().filter(|character| !character.is_control()).collect();
            format!("{LOCKED}: {}", sanitize(&reason))
        }
        None => LOCKED.to_owned(),
    };
    let mut flags = Vec::new();
    if worktree.locked {
        flags.push(lock_status);
    }
    if worktree.prunable {
        flags.push(PRUNABLE.to_owned());
    }
    if let Some(reason) = worktree.unavailable_reason {
        flags.push(reason.to_string());
    }
    let status = if flags.is_empty() { NO_STATUS.to_owned() } else { flags.join(", ") };
    [sanitize(branch), sanitize(head), status, sanitize(&worktree.path)]
}
