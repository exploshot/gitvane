use std::collections::BTreeMap;

use super::{render_table, sanitize};
use crate::copy;
use shared_types::{
    SubmoduleCheckout, SubmoduleEntry, SubmoduleInspection, SubmoduleListing, SubmoduleMetadata,
    SubmodulePresence,
};

const REMOTE_UNAVAILABLE: &str = "unavailable";
const UNDECLARED: &str = "undeclared";
const MISSING: &str = "missing";
const EMPTY: &str = "empty";
const NOT_REPOSITORY: &str = "not a repository";
const PRESENT: &str = "present";
const REFUSED: &str = "refused";
const UNREADABLE: &str = "unreadable";
const NO_COMMIT: &str = "-";

pub fn list(listing: &SubmoduleListing, checked_out: &BTreeMap<String, String>) -> String {
    let mut output = if listing.entries.is_empty() {
        if listing.truncation.is_some() || !listing.issues.is_empty() {
            format!("{}\n{}\n", copy::SUBMODULE_TITLE, copy::SUBMODULE_INCOMPLETE)
        } else {
            format!("{}\n{}\n", copy::SUBMODULE_TITLE, copy::SUBMODULE_NONE)
        }
    } else {
        let rows = listing
            .entries
            .iter()
            .map(|entry| row(entry, checked_out.get(&entry.path).map(String::as_str)))
            .collect();
        render_table(&copy::SUBMODULE_TITLE, headers(), rows)
    };
    if listing.truncation.is_some() {
        output.push_str(&format!("{}\n", copy::SUBMODULE_TRUNCATED));
    }
    if !listing.issues.is_empty() {
        output.push_str(&format!("{}\n", copy::submodule_issues(listing.issues.len())));
    }
    output
}

pub fn inspect(inspection: &SubmoduleInspection) -> String {
    let commit = inspection.checkout.head_oid();
    let rows = vec![row(&inspection.entry, commit)];
    let mut output = render_table(&copy::SUBMODULE_TITLE, headers(), rows);
    let checkout = match &inspection.checkout {
        SubmoduleCheckout::Missing => MISSING,
        SubmoduleCheckout::NotARepository => NOT_REPOSITORY,
        SubmoduleCheckout::Refused { .. } => REFUSED,
        SubmoduleCheckout::Unreadable { .. } => UNREADABLE,
        SubmoduleCheckout::Available { .. } => PRESENT,
    };
    output.push_str(&format!("{}\n", copy::submodule_checkout(checkout)));
    output
}

fn headers() -> [&'static str; 4] {
    [
        copy::SUBMODULE_HEADER_PATH.as_str(),
        copy::SUBMODULE_HEADER_REMOTE.as_str(),
        copy::SUBMODULE_HEADER_PRESENCE.as_str(),
        copy::SUBMODULE_HEADER_COMMIT.as_str(),
    ]
}

fn row(entry: &SubmoduleEntry, commit: Option<&str>) -> [String; 4] {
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
    let commit = match commit {
        Some(oid) => sanitize(oid),
        None => NO_COMMIT.to_owned(),
    };
    [sanitize(&entry.path), remote, presence.to_owned(), commit]
}
