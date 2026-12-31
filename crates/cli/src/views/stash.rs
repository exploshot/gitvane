use super::{render_table, sanitize};
use crate::copy;
use shared_types::{StashEntry, StashListing, StatusEntry};

const NO_BRANCH: &str = "-";

pub fn render(listing: &StashListing) -> String {
    if listing.entries.is_empty() {
        return format!("{}\n{}\n", copy::STASH_TITLE, copy::STASH_NONE);
    }
    let rows = listing.entries.iter().map(row).collect();
    let headers = [
        copy::STASH_HEADER_INDEX.as_str(),
        copy::STASH_HEADER_BRANCH.as_str(),
        copy::STASH_HEADER_MESSAGE.as_str(),
        "OID",
    ];
    render_table(&copy::STASH_TITLE, headers, rows)
}

fn row(entry: &StashEntry) -> [String; 4] {
    let branch = match &entry.branch_name {
        Some(branch) => branch.as_str(),
        None => NO_BRANCH,
    };
    [entry.index.to_string(), sanitize(branch), sanitize(&entry.message), sanitize(&entry.oid)]
}

pub fn saved(entry: &StashEntry) -> String {
    format!("{}\n", copy::stash_saved(entry.index, sanitize(&entry.message)))
}

pub fn applied(entries: &[StatusEntry]) -> String {
    if entries.is_empty() {
        return format!("{}\n", copy::STASH_CHANGED_NONE);
    }
    let rows = entries
        .iter()
        .map(|entry| {
            [
                super::status::letter(entry.index_status).to_owned(),
                super::status::letter(entry.worktree_status).to_owned(),
                sanitize(&entry.path),
            ]
        })
        .collect();
    let headers = [
        copy::STATUS_HEADER_INDEX.as_str(),
        copy::STATUS_HEADER_WORKTREE.as_str(),
        copy::STATUS_HEADER_PATH.as_str(),
    ];
    render_table(&copy::STASH_CHANGED_TITLE, headers, rows)
}
