use super::group_thousands;
use crate::symbols::{
    DETAIL_SEPARATOR, INSIGHTS_LINES_ADDED_SIGN, INSIGHTS_LINES_DELETED_SIGN,
    INSIGHTS_SELECTED_HOUR_SUFFIX,
};

pub const INSIGHTS_WEEKDAYS: [::texts::Text; 7] = [
    super::INSIGHTS_WEEKDAYS_0,
    super::INSIGHTS_WEEKDAYS_1,
    super::INSIGHTS_WEEKDAYS_2,
    super::INSIGHTS_WEEKDAYS_3,
    super::INSIGHTS_WEEKDAYS_4,
    super::INSIGHTS_WEEKDAYS_5,
    super::INSIGHTS_WEEKDAYS_6,
];
pub const INSIGHTS_MONTHS: [::texts::Text; 12] = [
    super::INSIGHTS_MONTHS_0,
    super::INSIGHTS_MONTHS_1,
    super::INSIGHTS_MONTHS_2,
    super::INSIGHTS_MONTHS_3,
    super::INSIGHTS_MONTHS_4,
    super::INSIGHTS_MONTHS_5,
    super::INSIGHTS_MONTHS_6,
    super::INSIGHTS_MONTHS_7,
    super::INSIGHTS_MONTHS_8,
    super::INSIGHTS_MONTHS_9,
    super::INSIGHTS_MONTHS_10,
    super::INSIGHTS_MONTHS_11,
];

pub fn insights_volume_summary(commits: u64) -> String {
    super::insights_in_range(group_thousands(commits), commits)
}

pub fn insights_churn_summary(added: &str, deleted: &str) -> String {
    super::insights_added_deleted(added, deleted)
}

pub fn insights_day_tooltip(day: &str, commits: u64) -> String {
    super::insights_commits_at(day, group_thousands(commits), commits)
}

pub fn insights_selected_slot(weekday: &str, hour: u8) -> String {
    format!(" \u{b7} {weekday} {hour:02}{INSIGHTS_SELECTED_HOUR_SUFFIX}")
}

pub fn insights_byline(author: &str, date: Option<&str>) -> String {
    match date {
        Some(date) => format!("{author}{DETAIL_SEPARATOR}{date}"),
        None => author.to_owned(),
    }
}

pub fn insights_period_commits_tooltip(date: &str, commits: u64) -> String {
    insights_day_tooltip(date, commits)
}

pub fn insights_period_churn_tooltip(date: &str, added: &str, deleted: &str) -> String {
    format!("{date}: {INSIGHTS_LINES_ADDED_SIGN}{added} {INSIGHTS_LINES_DELETED_SIGN}{deleted}")
}

pub fn insights_slot_tooltip(weekday: &str, hour: u8, commits: u64) -> String {
    insights_day_tooltip(&format!("{weekday} {hour:02}{INSIGHTS_SELECTED_HOUR_SUFFIX}"), commits)
}
