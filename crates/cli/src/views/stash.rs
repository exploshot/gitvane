use super::{render_table, sanitize};
use shared_types::{StashEntry, StashListing};

const TITLE: &str = "Stashes";
const HEADERS: [&str; 4] = ["INDEX", "BRANCH", "MESSAGE", "OID"];
const EMPTY: &str = "Stashes\nNo stashes.\n";
const NO_BRANCH: &str = "-";
const SAVED_PREFIX: &str = "Saved stash@";

pub fn render(listing: &StashListing) -> String {
    if listing.entries.is_empty() {
        return EMPTY.to_owned();
    }
    let rows = listing.entries.iter().map(row).collect();
    render_table(TITLE, HEADERS, rows)
}

fn row(entry: &StashEntry) -> [String; 4] {
    let branch = match &entry.branch_name {
        Some(branch) => branch.as_str(),
        None => NO_BRANCH,
    };
    [entry.index.to_string(), sanitize(branch), sanitize(&entry.message), sanitize(&entry.oid)]
}

pub fn saved(entry: &StashEntry) -> String {
    format!("{SAVED_PREFIX}{}: {}\n", entry.index, sanitize(&entry.message))
}
