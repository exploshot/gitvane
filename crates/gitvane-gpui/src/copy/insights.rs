pub const JOB_LOADING_INSIGHTS: &str = "Loading repository insights";
pub const INSIGHTS_FAILED: &str = "Could not load repository insights";
pub const INSIGHTS_OPEN: &str = "Insights";
pub const INSIGHTS_REFRESH: &str = "Refresh";
pub const INSIGHTS_HEADING: &str = "Repository insights";
pub const INSIGHTS_ACTIVITY: &str = "Activity";
pub const INSIGHTS_CUSTOM_RANGE: &str = "Custom range";
pub const INSIGHTS_LESS: &str = "Less";
pub const INSIGHTS_MORE_ACTIVITY: &str = "More";
pub const INSIGHTS_ADDITIONS: &str = "Additions";
pub const INSIGHTS_DELETIONS: &str = "Deletions";
pub const INSIGHTS_LEGEND_BULLET: &str = "\u{25cf} ";
pub const INSIGHTS_EMPTY: &str = "No commits in this range.";
pub const INSIGHTS_UNAVAILABLE_REPOSITORY: &str = "Insights are unavailable for this repository.";
pub const INSIGHTS_UNAVAILABLE_REMOTE: &str = "Insights are unavailable in a remote session.";
pub const INSIGHTS_UNAVAILABLE_INDEX: &str = "The history index is unavailable.";
pub const INSIGHTS_UNAVAILABLE_CACHE: &str = "The insights cache is unavailable.";
pub const INSIGHTS_RANGE_30: &str = "30d";
pub const INSIGHTS_RANGE_90: &str = "90d";
pub const INSIGHTS_RANGE_YEAR: &str = "1y";
pub const INSIGHTS_RANGE_ALL: &str = "All";
pub const INSIGHTS_GROUP_DAY: &str = "Day";
pub const INSIGHTS_GROUP_WEEK: &str = "Week";
pub const INSIGHTS_GROUP_MONTH: &str = "Month";
pub const INSIGHTS_FROM_PLACEHOLDER: &str = "From YYYY-MM-DD";
pub const INSIGHTS_THROUGH_PLACEHOLDER: &str = "Through YYYY-MM-DD";
pub const INSIGHTS_TOTAL_COMMITS: &str = "Total commits";
pub const INSIGHTS_TOTAL_ADDITIONS: &str = "Total additions";
pub const INSIGHTS_TOTAL_DELETIONS: &str = "Total deletions";
pub const INSIGHTS_ACTIVE_DAYS: &str = "Active days";
pub const INSIGHTS_CALENDAR: &str = "Contribution calendar";
pub const INSIGHTS_PUNCH_CARD: &str = "Commit times (UTC)";
pub const INSIGHTS_VOLUME: &str = "Commit volume";
pub const INSIGHTS_CHURN: &str = "Lines added and deleted";
pub const INSIGHTS_LARGEST: &str = "Largest commits";
pub const INSIGHTS_MATCHES: &str = "Matching commits";
pub const INSIGHTS_SHOW_MORE: &str = "Show more";
pub const INSIGHTS_LOAD_MORE: &str = "Load more";
pub const INSIGHTS_CLEAR_SELECTION: &str = "Clear selection";
pub const INSIGHTS_NO_MATCHES: &str = "No matching commits.";
pub const INSIGHTS_WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub const INSIGHTS_SELECTED_DAYS_MID: &str = " to ";
pub const INSIGHTS_SELECTED_WEEKDAY_LEAD: &str = " \u{b7} ";
pub const INSIGHTS_SELECTED_HOUR_SUFFIX: &str = ":00";
pub const INSIGHTS_LINES_ADDED_SIGN: &str = "+";
pub const INSIGHTS_LINES_DELETED_SIGN: &str = "-";
pub const INSIGHTS_AUTHOR_SEPARATOR: &str = " \u{b7} ";

pub fn insights_volume_summary(count: &str) -> String {
    format!("{count} commits in this range")
}

pub fn insights_churn_summary(added: &str, deleted: &str) -> String {
    format!("{added} added{INSIGHTS_AUTHOR_SEPARATOR}{deleted} deleted")
}

pub fn insights_day_tooltip(day: &str, count: &str) -> String {
    format!("{day}: {count} commits")
}

pub fn insights_selected_days(from: &str, through: &str) -> String {
    format!("{from}{INSIGHTS_SELECTED_DAYS_MID}{through}")
}

pub fn insights_selected_slot(weekday: &str, hour: u8) -> String {
    format!("{INSIGHTS_SELECTED_WEEKDAY_LEAD}{weekday} {hour:02}{INSIGHTS_SELECTED_HOUR_SUFFIX}")
}

pub fn insights_byline(author: &str, date: Option<&str>) -> String {
    match date {
        Some(date) => format!("{author}{INSIGHTS_AUTHOR_SEPARATOR}{date}"),
        None => author.to_owned(),
    }
}
