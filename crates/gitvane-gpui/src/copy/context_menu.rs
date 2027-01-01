pub fn batch_item_failed(failure: &str, name: &str) -> String {
    format!("{failure}: {name}")
}

pub fn batch_failed(failure: &str, count: usize) -> String {
    format!("{failure} ({count})")
}

pub fn remote_branch_deleted(remote: &str, branch: &str) -> String {
    super::remote_branch_deleted_line(branch, remote)
}

pub fn menu_file_notes(count: usize) -> String {
    super::menu_file_note_count(count)
}

pub fn not_discarded(new: usize, staged: usize, conflicted: usize) -> Option<String> {
    let named: Vec<String> = [
        (new > 0).then(|| super::kept_new_files(new)),
        (staged > 0).then(|| super::kept_staged_changes(staged)),
        (conflicted > 0)
            .then(|| super::common_count_one_conflicted_file_other_conflicted(conflicted)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!named.is_empty()).then(|| super::not_discarded_line(named.join(", ")))
}

pub fn pick_merges(names: &str) -> String {
    super::pick_merges_refused(names)
}

pub fn named_picks(names: &[String], limit: usize, separator: &str) -> String {
    let shown = names.iter().take(limit).cloned().collect::<Vec<_>>().join(separator);
    match names.len().checked_sub(limit).filter(|rest| *rest > 0) {
        Some(rest) => format!("{shown}{separator}{}", super::picks_and_more(rest)),
        None => shown,
    }
}

pub use super::workdir_compare_subject as worktree_wip_subject;

pub fn tag_at_remote_subject(remote: &str, tag: &str, object: &str, local: Option<&str>) -> String {
    match local {
        Some(local) => super::tag_at_remote_other(tag, remote, object, local),
        None => super::tag_at_remote(tag, remote),
    }
}

pub const CONFIRM_WARNING_RESET_HARD: ::texts::Text = super::DISCARD_RESET_WARNING;
pub const CONFIRM_WARNING_RESTORE_FILE: ::texts::Text = super::DISCARD_FILE_WARNING;
pub const CONFIRM_WARNING_DROP_STASH: ::texts::Text = super::DROP_STASH_WARNING;

pub fn parent_choice(number: usize, short_sha: &str, summary: Option<&str>) -> String {
    match summary {
        Some(summary) => format!("{number}. {short_sha} {summary}"),
        None => format!("{number}. {short_sha}"),
    }
}

pub fn confirm_commit_subject(short_sha: &str, summary: &str) -> String {
    format!("{short_sha} {summary}")
}

pub fn menu_delete_folder_branches(count: usize) -> String {
    super::menu_folder_delete(count)
}

pub fn menu_delete_folder_remote_branches(count: usize) -> String {
    super::menu_folder_delete_remote(count)
}

pub fn folder_subject(
    prefix: &str,
    count: usize,
    remote: Option<&str>,
    skipped: usize,
    unmerged: usize,
) -> String {
    let folder = match remote {
        Some(remote) => super::folder_branches_remote(count, prefix, remote),
        None => super::folder_branches(count, prefix),
    };
    let skipped = match (skipped, remote) {
        (0, _) => String::new(),
        (skipped, None) => super::folder_skipped_checked_out(skipped),
        (skipped, Some(_)) => super::folder_skipped_unusable(skipped),
    };
    let unmerged = match unmerged {
        0 => String::new(),
        count => super::folder_skipped_unmerged(count),
    };
    format!("{folder}{skipped}{unmerged}")
}

pub fn menu_push_tag(remote: &str) -> String {
    super::menu_push_tag_to(remote)
}
