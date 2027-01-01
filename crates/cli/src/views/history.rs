use super::{render_table, sanitize, shell_quote};
use crate::copy;
use shared_types::history_purge::{PurgeFinalized, PurgeManifest, PurgeReport};

fn ref_headers() -> [&'static str; 4] {
    [
        copy::HISTORY_HEADER_REF.as_str(),
        copy::HISTORY_HEADER_OLD.as_str(),
        copy::HISTORY_HEADER_NEW.as_str(),
        copy::HISTORY_HEADER_BACKUP.as_str(),
    ]
}

pub fn report(report: &PurgeReport, dry_run: bool) -> String {
    let summary = [
        copy::history_purge_id(sanitize(&report.purge_id)),
        copy::history_scanned(report.commits_scanned),
        copy::history_rewritten(report.commits_rewritten),
        copy::history_dropped(report.commits_dropped),
        copy::history_blobs_removed(report.blobs_removed),
        copy::history_blobs_redacted(report.blobs_redacted),
        copy::history_signatures(report.signatures_dropped),
    ];
    let mut text: String = summary.iter().map(|line| format!("{line}\n")).collect();
    if report.removed_path_count > 0 {
        text.push_str(&format!("{}\n", copy::HISTORY_MATCHED));
        for path in report.reported_paths(copy::history_more_paths) {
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
    text.push_str(&render_table(&copy::HISTORY_AFFECTED, ref_headers(), rows));
    if !dry_run {
        text.push_str(&format!("{}\n", copy::HISTORY_RECOVERABLE));
        let id = sanitize(&report.purge_id);
        text.push_str(&format!("{}\n", copy::history_undo(&id)));
        text.push_str(&format!("{}\n", copy::history_finalize(&id)));
    }
    for remote in &report.remotes_containing {
        let line = copy::history_force_push(
            shell_quote(&remote.remote),
            shell_quote(&remote.branch),
            shell_quote(&remote.old_remote_oid),
        );
        text.push_str(&format!("{line}\n"));
    }
    text.push_str(&format!("{}\n{}\n", copy::HISTORY_ROTATE, copy::HISTORY_LFS));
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
    let headers = [
        copy::HISTORY_HEADER_PURGE.as_str(),
        copy::HISTORY_HEADER_REFS.as_str(),
        copy::HISTORY_HEADER_SIGNED.as_str(),
    ];
    render_table(&copy::HISTORY_PURGES, headers, rows)
}

pub fn finalized(purge_id: &str, finalized: &PurgeFinalized) -> String {
    let mut text = format!("{}\n", copy::history_finalized(sanitize(purge_id)));
    for reflog in &finalized.removed_reflogs {
        text.push_str(&format!("{}\n", copy::history_reflog(sanitize(reflog))));
    }
    for kept in &finalized.kept_unchecked {
        text.push_str(&format!("{}\n", sanitize(&texts::outcomes::kept_content(kept))));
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
    render_table(&copy::HISTORY_RESTORED, ref_headers(), rows)
}
