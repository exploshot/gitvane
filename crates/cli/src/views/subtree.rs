use super::{render_table, sanitize};
use shared_types::{SubtreeEntry, SubtreeListing, SubtreeProvenanceSkips, SubtreePushOutcome};

const TITLE: &str = "Subtrees";
const HEADERS: [&str; 3] = ["PREFIX", "REMOTE", "LAST SYNC"];
const NO_SUBTREES: &str = "Subtrees\nNo subtrees.\n";
const INCOMPLETE: &str =
    "Listing incomplete: older commits may be unscanned or have unreadable metadata.\n";
const SKIPPED_WARNING: &str = "Warning: provenance checks skipped some history";
const REMOTE_UNRECORDED: &str = "remote not recorded";

pub fn list(listing: &SubtreeListing) -> String {
    let complete = listing.complete && listing.malformed_count == 0;
    if listing.entries.is_empty() && complete {
        return NO_SUBTREES.to_owned();
    }
    if listing.entries.is_empty() {
        return format!("{TITLE}\n{INCOMPLETE}");
    }
    let rows = listing.entries.iter().map(row).collect();
    let mut rendered = render_table(TITLE, HEADERS, rows);
    if !complete {
        rendered.push_str(INCOMPLETE);
    }
    rendered
}

pub fn entry(action: &str, entry: &SubtreeEntry, requested_remote: &str) -> String {
    let remote = match entry.remote_hint.as_deref() {
        Some(remote) => remote,
        None => requested_remote,
    };
    format!(
        "{action} {} from {} at {}\n",
        sanitize(&entry.prefix),
        sanitize(remote),
        sanitize(&entry.last_sync_commit)
    )
}

pub fn pushed(action: &str, prefix: &str, remote: &str, outcome: &SubtreePushOutcome) -> String {
    let mut rendered = format!(
        "{action} {} to {} at {}\n",
        sanitize(prefix),
        sanitize(remote),
        sanitize(&outcome.split_commit)
    );
    if !outcome.skipped.is_empty() {
        rendered.push_str(&skipped_warning(&outcome.skipped));
    }
    rendered
}

fn skipped_warning(skipped: &SubtreeProvenanceSkips) -> String {
    format!(
        "{SKIPPED_WARNING}: {} malformed trailers, {} missing split tips, {} unreadable refs\n",
        skipped.malformed_trailers, skipped.missing_split_tips, skipped.unpeelable_refs
    )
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
