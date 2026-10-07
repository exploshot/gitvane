use super::{render_table, sanitize};
use shared_types::{SubtreeEntry, SubtreeListing};

const TITLE: &str = "Subtrees";
const HEADERS: [&str; 3] = ["PREFIX", "REMOTE", "LAST SYNC"];
const NO_SUBTREES: &str = "Subtrees\nNo subtrees.\n";
const INCOMPLETE: &str = "Listing incomplete: older commits were not scanned.\n";
const REMOTE_UNRECORDED: &str = "remote not recorded";

pub fn list(listing: &SubtreeListing) -> String {
    if listing.entries.is_empty() && listing.complete {
        return NO_SUBTREES.to_owned();
    }
    if listing.entries.is_empty() {
        return format!("{TITLE}\n{INCOMPLETE}");
    }
    let rows = listing.entries.iter().map(row).collect();
    let mut rendered = render_table(TITLE, HEADERS, rows);
    if !listing.complete {
        rendered.push_str(INCOMPLETE);
    }
    rendered
}

pub fn entry(action: &str, entry: &SubtreeEntry) -> String {
    match entry.remote_hint.as_deref() {
        Some(remote) => format!(
            "{action} {} from {} at {}\n",
            sanitize(&entry.prefix),
            sanitize(remote),
            sanitize(&entry.last_sync_commit)
        ),
        None => format!(
            "{action} {} at {}\n",
            sanitize(&entry.prefix),
            sanitize(&entry.last_sync_commit)
        ),
    }
}

fn row(entry: &SubtreeEntry) -> [String; 3] {
    [sanitize(&entry.prefix), sanitize(remote(entry)), sanitize(&entry.last_sync_commit)]
}

fn remote(entry: &SubtreeEntry) -> &str {
    match entry.remote_hint.as_deref() {
        Some(remote) => remote,
        None => REMOTE_UNRECORDED,
    }
}
