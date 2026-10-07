use super::{render_table, sanitize};
use shared_types::{
    SubmoduleCheckout, SubmoduleEntry, SubmoduleInspection, SubmoduleListing, SubmoduleMetadata,
    SubmodulePresence,
};

const TITLE: &str = "Submodules";
const HEADERS: [&str; 3] = ["PATH", "REMOTE", "PRESENCE"];
const NO_SUBMODULES: &str = "Submodules\nNo submodules.\n";
const INCOMPLETE_SUBMODULES: &str = "Submodules\nSubmodule listing unavailable or incomplete.\n";
const REMOTE_UNAVAILABLE: &str = "unavailable";
const UNDECLARED: &str = "undeclared";
const MISSING: &str = "missing";
const EMPTY: &str = "empty";
const NOT_REPOSITORY: &str = "not a repository";
const PRESENT: &str = "present";
const REFUSED: &str = "refused";
const UNREADABLE: &str = "unreadable";
const TRUNCATED: &str = "Listing truncated.\n";
const ISSUES: &str = "Metadata issues";

pub fn list(listing: &SubmoduleListing) -> String {
    let mut output = if listing.entries.is_empty() {
        if listing.truncation.is_some() || !listing.issues.is_empty() {
            INCOMPLETE_SUBMODULES.to_owned()
        } else {
            NO_SUBMODULES.to_owned()
        }
    } else {
        let rows = listing.entries.iter().map(row).collect();
        render_table(TITLE, HEADERS, rows)
    };
    if listing.truncation.is_some() {
        output.push_str(TRUNCATED);
    }
    if !listing.issues.is_empty() {
        output.push_str(&format!("{ISSUES}: {}\n", listing.issues.len()));
    }
    output
}

pub fn inspect(inspection: &SubmoduleInspection) -> String {
    let mut output = render_table(TITLE, HEADERS, vec![row(&inspection.entry)]);
    let checkout = match &inspection.checkout {
        SubmoduleCheckout::Missing => MISSING,
        SubmoduleCheckout::NotARepository => NOT_REPOSITORY,
        SubmoduleCheckout::Refused { .. } => REFUSED,
        SubmoduleCheckout::Unreadable { .. } => UNREADABLE,
        SubmoduleCheckout::Available { .. } => PRESENT,
    };
    output.push_str(&format!("Checkout: {checkout}\n"));
    output
}

fn row(entry: &SubmoduleEntry) -> [String; 3] {
    let remote = match &entry.metadata {
        SubmoduleMetadata::Configured { url: Some(url), .. } => sanitize(&url.display),
        SubmoduleMetadata::Configured { url: None, .. } => REMOTE_UNAVAILABLE.to_owned(),
        SubmoduleMetadata::Undeclared => UNDECLARED.to_owned(),
    };
    let presence = match &entry.presence {
        SubmodulePresence::Missing => MISSING,
        SubmodulePresence::Empty => EMPTY,
        SubmodulePresence::NotARepository => NOT_REPOSITORY,
        SubmodulePresence::Present => PRESENT,
        SubmodulePresence::Refused { .. } => REFUSED,
    };
    [sanitize(&entry.path), remote, presence.to_owned()]
}
