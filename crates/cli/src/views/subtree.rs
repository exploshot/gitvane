use super::{render_table, sanitize};
use crate::copy;
use shared_types::{SubtreeEntry, SubtreeListing, SubtreePushOutcome};
use texts::outcomes::subtree_skips;

const SKIPPED_SEPARATOR: &str = ", ";

pub fn list(listing: &SubtreeListing) -> String {
    let complete = listing.complete && listing.malformed_count == 0;
    if listing.entries.is_empty() && complete {
        return format!("{}\n{}\n", copy::COMMON_SUBTREES, copy::SUBTREE_NONE_LINE);
    }
    if listing.entries.is_empty() {
        return format!("{}\n{}\n", copy::COMMON_SUBTREES, copy::SUBTREE_INCOMPLETE_LINE);
    }
    let rows = listing.entries.iter().map(row).collect();
    let headers = [
        copy::SUBTREE_HEADER_PREFIX.as_str(),
        copy::COMMON_REMOTE_HEADER.as_str(),
        copy::SUBTREE_HEADER_LAST_SYNC.as_str(),
    ];
    let mut rendered = render_table(&copy::COMMON_SUBTREES, headers, rows);
    if !complete {
        rendered.push_str(&format!("{}\n", copy::SUBTREE_INCOMPLETE_LINE));
    }
    rendered
}

pub type Synced = fn(String, String, String) -> String;

pub fn entry(synced: Synced, entry: &SubtreeEntry, requested_remote: &str) -> String {
    let remote = match entry.remote_hint.as_deref() {
        Some(remote) => remote,
        None => requested_remote,
    };
    let line = synced(sanitize(&entry.prefix), sanitize(remote), sanitize(&entry.last_sync_commit));
    format!(
        "{line}
"
    )
}

pub fn pushed(prefix: &str, remote: &str, outcome: &SubtreePushOutcome) -> String {
    let line =
        copy::subtree_pushed(sanitize(prefix), sanitize(remote), sanitize(&outcome.split_commit));
    let mut rendered = format!(
        "{line}
"
    );
    if !outcome.skipped.is_empty() {
        let lines = subtree_skips(&outcome.skipped).join(SKIPPED_SEPARATOR);
        rendered.push_str(&format!(
            "{}
",
            copy::subtree_skipped(lines)
        ));
    }
    rendered
}

fn row(entry: &SubtreeEntry) -> [String; 3] {
    [sanitize(&entry.prefix), sanitize(remote(entry)), sanitize(&entry.last_sync_commit)]
}

fn remote(entry: &SubtreeEntry) -> &str {
    match entry.remote_hint.as_deref() {
        Some(remote) => remote,
        None => copy::SUBTREE_REMOTE_UNRECORDED.as_str(),
    }
}
