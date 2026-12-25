use super::{render_table, sanitize, shell_quote};
use shared_types::history_purge::{PurgeFinalized, PurgeManifest, PurgeReport};

const REF_HEADERS: [&str; 4] = ["REF", "OLD", "NEW", "BACKUP"];
const PURGE_HEADERS: [&str; 3] = ["PURGE_ID", "REFS", "SIGNED_COMMITS"];
const RECOVERABLE_NOTICE: &str = "Purged objects remain recoverable until finalized.\n";
const ROTATION_NOTICE: &str = "Rotate exposed secrets. History removal does not revoke them. Forks and provider PR caches may retain them.\n";
const REMOVED_REFLOG_NOTICE: &str =
    "Removed the reflog of a deleted reference, which named purged content";
const LFS_NOTICE: &str =
    "LFS pointer files are purged as paths; LFS object storage is untouched.\n";

pub fn report(report: &PurgeReport, dry_run: bool) -> String {
    let mut text = format!(
        "purge id: {}\ncommits scanned: {}\ncommits rewritten: {}\ncommits dropped: {}\nblobs removed: {}\nblobs redacted: {}\nsignatures dropped: {}\n",
        sanitize(&report.purge_id),
        report.commits_scanned,
        report.commits_rewritten,
        report.commits_dropped,
        report.blobs_removed,
        report.blobs_redacted,
        report.signatures_dropped,
    );
    if report.removed_path_count > 0 {
        text.push_str("Matched paths\n");
        for path in report.reported_paths(|remaining| format!("and {remaining} more")) {
            text.push_str(&format!("{path}\n"));
        }
    }
    let rows = report
        .refs_updated
        .iter()
        .map(|change| {
            [
                sanitize(&change.ref_name),
                sanitize(&change.old_oid),
                sanitize(&change.new_oid),
                sanitize(&change.backup_ref),
            ]
        })
        .collect();
    text.push_str(&render_table("Affected refs", REF_HEADERS, rows));
    if !dry_run {
        text.push_str(RECOVERABLE_NOTICE);
        text.push_str(&format!("Undo: gv history purge-undo {}\n", sanitize(&report.purge_id)));
        text.push_str(&format!(
            "Finalize: gv history purge-finalize {}\n",
            sanitize(&report.purge_id)
        ));
    }
    for remote in &report.remotes_containing {
        text.push_str(&format!(
            "Force push: gv push {} {} --expected-remote-oid {}\n",
            shell_quote(&remote.remote),
            shell_quote(&remote.branch),
            shell_quote(&remote.old_remote_oid),
        ));
    }
    text.push_str(ROTATION_NOTICE);
    text.push_str(LFS_NOTICE);
    text
}

pub fn purges(manifests: &[PurgeManifest]) -> String {
    let rows = manifests
        .iter()
        .map(|manifest| {
            [
                sanitize(&manifest.purge_id),
                manifest.refs.len().to_string(),
                manifest.signed_commit_count.to_string(),
            ]
        })
        .collect();
    render_table("History purges", PURGE_HEADERS, rows)
}

pub fn finalized(purge_id: &str, finalized: &PurgeFinalized) -> String {
    let mut text = format!(
        "Finalized purge {}. Backup refs removed; saved discards in this repository are gone too.\n",
        sanitize(purge_id)
    );
    for reflog in &finalized.removed_reflogs {
        text.push_str(&format!("{REMOVED_REFLOG_NOTICE}: {}\n", sanitize(reflog)));
    }
    for kept in &finalized.kept_unchecked {
        text.push_str(&format!("{}\n", sanitize(kept)));
    }
    text
}

pub fn undone(report: &PurgeReport) -> String {
    let rows = report
        .refs_updated
        .iter()
        .map(|change| {
            [
                sanitize(&change.ref_name),
                sanitize(&change.new_oid),
                sanitize(&change.old_oid),
                sanitize(&change.backup_ref),
            ]
        })
        .collect();
    render_table("Restored refs", REF_HEADERS, rows)
}
