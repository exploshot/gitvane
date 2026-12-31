use super::{HISTORY_EMPTY, SIDEBAR_HEAD_CLEAN};

use super::DETACHED_HEAD;
use crate::symbols::DETAIL_SEPARATOR;
use shared_types::text_safety::escape_control;

pub fn sidebar_fetch_remote(remote: &str) -> String {
    format!("Fetch {remote}")
}

pub fn open_preview_summary(branch: Option<&str>, dirty_files: usize) -> String {
    let branch = match branch {
        Some(branch) => branch,
        None => DETACHED_HEAD.as_str(),
    };
    let status = if dirty_files == 0 {
        SIDEBAR_HEAD_CLEAN.to_owned()
    } else {
        super::changed_file_count(dirty_files)
    };
    format!("{branch}{DETAIL_SEPARATOR}{status}")
}

const BYTES_PER_GIBIBYTE: f64 = (1u64 << 30) as f64;

pub fn host_specs(cpu_count: u32, memory_bytes: u64, kernel: &str) -> String {
    let cores = super::core_count(cpu_count);
    let memory = memory_bytes as f64 / BYTES_PER_GIBIBYTE;
    let memory = super::decimal(memory, 1);
    format!("{cores}{DETAIL_SEPARATOR}{memory} GiB{DETAIL_SEPARATOR}{kernel}")
}

pub fn operation_job_label(operation: &str, repository: &str) -> String {
    format!("{operation} · {repository}")
}

pub fn stash_ref(index: usize) -> String {
    format!("stash@{{{index}}}")
}

pub fn find_counter(position: Option<usize>, total: usize) -> String {
    match position {
        Some(at) => super::find_counter_of(at + 1, total),
        None => super::find_counter_results(total),
    }
}

pub fn unborn_branch_label(branch: &str) -> String {
    format!("{branch} ({HISTORY_EMPTY})")
}

pub const REPOSITORY_PATH_UNNAMED: &str = "The repository path has no directory name";

pub fn compare_subject(old: &str, new: &str, path: Option<&str>) -> String {
    match path {
        Some(path) => format!("{old}..{new} -- {path}"),
        None => format!("{old}..{new}"),
    }
}

pub fn code_search_unsearched(commits: u32) -> String {
    super::code_search_unsearched_line(commits, git_engine::MAX_HISTORY_SEARCH_COMMITS)
}

pub fn worktree_tooltip(path: &str, reason: &str) -> String {
    format!("{path}\n{reason}")
}
pub fn worktree_name_branch(name: &str, branch: &str) -> String {
    format!("{name}{DETAIL_SEPARATOR}{branch}")
}
pub fn worktree_overlap_partner_line(
    partner: &str,
    files: &[String],
    hidden_files: usize,
) -> String {
    let mut shown = files.join(", ");
    if hidden_files > 0 {
        shown.push(' ');
        shown.push_str(&super::overlap_hidden_files(hidden_files));
    }
    super::overlap_partner(partner, shown)
}
pub fn worktree_overlap_hint(lines: &[String], hidden_partners: usize) -> String {
    let mut text = lines.join("\n");
    if hidden_partners > 0 {
        text.push('\n');
        text.push_str(&super::overlap_hidden_partners(hidden_partners));
    }
    text
}
pub fn graph_wip_count(symbol: &str, count: usize) -> String {
    format!("{symbol} {count}")
}

pub fn graph_unlinked_worktrees(paths: &[String]) -> String {
    super::also_checked_out(paths.join(", "))
}

pub fn ref_overflow(count: usize) -> String {
    format!("+{count}")
}

#[derive(Debug, Clone, Copy)]
pub enum BranchLink<'a> {
    Untracked,
    Upstream(&'a str),
    TrackedBy(&'a str),
}

pub const BRANCH_TIP_UPSTREAM: &str = "Upstream";

pub fn branch_card_relation(local: &str, upstream: &str, ahead: u32, behind: u32) -> String {
    match (ahead, behind) {
        (0, 0) => super::branch_up_to_date(local, upstream),
        (ahead, 0) => super::branch_ahead_of(local, ahead, upstream),
        (0, behind) => super::branch_behind_of(local, behind, upstream),
        (ahead, behind) => super::branch_diverged_from(local, ahead, behind, upstream),
    }
}

pub fn trust_folder_subject(
    folder: &std::path::Path,
    refused: &std::path::Path,
    owner: &str,
) -> String {
    let shown = |path: &std::path::Path| escape_control(&path.to_string_lossy());
    if folder == refused {
        super::trust_folder_owned(shown(folder), owner)
    } else {
        super::trust_folder_allows(shown(refused), owner, shown(folder))
    }
}
