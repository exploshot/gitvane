pub fn saved_view_unrenderable(name: &str) -> String {
    super::saved_view_not_writable(name)
}

pub fn saved_match_count(matched: u32, truncated: bool) -> String {
    format!("{matched}{}", if truncated { "+" } else { "" })
}
pub fn saved_preview(matched: u32, truncated: bool) -> String {
    super::saved_matching(saved_match_count(matched, truncated))
}

pub fn pr_sync_skipped(count: usize) -> String {
    super::pr_sync_skipped_count(count)
}

pub fn pr_notice_team_current(teams: usize) -> String {
    super::pr_team_current(teams)
}

pub fn pr_notice_team_refreshed(teams: usize) -> String {
    super::pr_team_refreshed(teams)
}

pub fn pr_number(number: impl std::fmt::Display) -> String {
    format!("#{number}")
}

pub fn pr_additions(additions: i64) -> String {
    format!("+{additions}")
}

pub fn pr_deletions(deletions: i64) -> String {
    format!("−{deletions}")
}

pub fn pr_change_size(additions: i64, deletions: i64) -> String {
    format!("{} {}", pr_additions(additions), pr_deletions(deletions))
}

pub fn pr_sync_remote(account: &str, repository: &str) -> String {
    format!("{account}, {repository}")
}

pub fn pr_sync_failure_detail(account: &str, reason: &str) -> String {
    format!("{account}: {reason}")
}

pub fn counted_filter_chip(label: &str, count: usize) -> String {
    format!("{label} {count}")
}

pub fn pr_filter_chip(label: &str) -> String {
    format!("{label} ×")
}

pub fn saved_chip_label(negated: bool, field: &str, value: &str) -> String {
    match negated {
        true => super::saved_chip_not(field, value),
        false => format!("{field}: {value}"),
    }
}

pub fn local_pull_requests_failed_in(repository: &str) -> String {
    super::pr_local_load_failed_in_repository(repository)
}

pub const PR_DEFER_PLACEHOLDER: &str = "3d";
