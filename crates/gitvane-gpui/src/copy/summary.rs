pub const RECENT_FILTER_EMPTY: &str = "No repositories match this view.";
pub const SUMMARY_LABEL: &str = "Workspace overview";
pub const SUMMARY_REPOSITORIES: &str = "Repositories";
pub const SUMMARY_ATTENTION: &str = "Needs attention";
pub const SUMMARY_AWAITING_REVIEW: &str = "Awaiting review";
pub const SUMMARY_AUTHORED: &str = "Your pull requests";

pub fn repositories_checked(ready: usize, total: usize) -> String {
    format!("{ready} of {total} checked")
}

pub fn attention_of_total(total: usize) -> String {
    match total {
        1 => "of 1 repository".to_owned(),
        _ => format!("of {total} repositories"),
    }
}

pub fn attention_of_checked(checked: usize) -> String {
    format!("of {checked} checked")
}
