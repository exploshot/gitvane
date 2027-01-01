use super::history_purge_paths_remainder;
use super::{HISTORY_PURGE_FINALIZED, HISTORY_PURGE_MATCHED_PATHS};

use shared_types::repository_insights::HistorySizeUnavailable;

pub fn history_purge_size_unavailable(reason: HistorySizeUnavailable) -> &'static str {
    match reason {
        HistorySizeUnavailable::Repository => super::HISTORY_PURGE_SIZE_REPOSITORY,
        HistorySizeUnavailable::Head => super::HISTORY_PURGE_SIZE_HEAD,
        HistorySizeUnavailable::Path => super::HISTORY_PURGE_SIZE_PATH,
        HistorySizeUnavailable::ScanLimit => super::HISTORY_PURGE_SIZE_SCAN_LIMIT,
        HistorySizeUnavailable::Shallow => super::HISTORY_PURGE_SIZE_SHALLOW,
        HistorySizeUnavailable::Changed => super::HISTORY_PURGE_SIZE_CHANGED,
        HistorySizeUnavailable::RemoteSession => super::HISTORY_PURGE_SIZE_REMOTE,
    }
    .as_str()
}

pub fn history_purge_size_estimate(bytes: u64) -> String {
    super::history_purge_recoverable(super::scaled_bytes(u128::from(bytes)))
}

pub fn history_purge_size_row(bytes: u64, location: &str, first: &str, last: &str) -> String {
    super::history_purge_size_line(super::scaled_bytes(u128::from(bytes)), location, first, last)
}

pub fn history_purge_ref_change(ref_name: &str, old: &str, new: &str) -> String {
    format!("{ref_name} {old} \u{2192} {new}")
}

pub fn history_purge_remote(remote: &str, branch: &str, oid: &str) -> String {
    format!("{remote}/{branch} {oid}")
}

pub fn history_purge_previous_row(id: &str, refs: usize, timestamp: i64) -> String {
    format!("{id} \u{b7} {} \u{b7} {timestamp}", super::history_purge_ref_count(refs))
}

pub fn history_purge_finalized(finalized: &shared_types::history_purge::PurgeFinalized) -> String {
    let mut lines = vec![HISTORY_PURGE_FINALIZED.to_owned()];
    if !finalized.removed_reflogs.is_empty() {
        let reflogs = finalized.removed_reflogs.join(", ");
        lines.push(super::history_purge_removed_reflogs(reflogs));
    }
    lines.extend(finalized.kept_unchecked.iter().map(texts::outcomes::kept_content));
    shared_types::text_safety::sanitize(&lines.join(". "))
}

pub fn history_purge_paths(
    report: &shared_types::history_purge::PurgeReport,
) -> Option<(&'static str, Vec<String>)> {
    if report.removed_path_count == 0 {
        return None;
    }
    Some((
        HISTORY_PURGE_MATCHED_PATHS.as_str(),
        report.reported_paths(history_purge_paths_remainder),
    ))
}
