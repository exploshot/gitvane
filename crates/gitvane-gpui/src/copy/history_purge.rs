use shared_types::repository_insights::HistorySizeUnavailable;

pub const HISTORY_PURGE_TITLE: &str = "Remove from history";
pub const HISTORY_PURGE_CLOSE: &str = "Close";
pub const HISTORY_PURGE_BACK: &str = "Back";
pub const HISTORY_PURGE_PREVIEW: &str = "Preview changes";
pub const HISTORY_PURGE_RUN: &str = "Remove from history";
pub const HISTORY_PURGE_ROTATION: &str = "Rotate any leaked secret. Removing local history does not revoke it. Other clones, forks, provider caches and pull request refs may retain the old objects.";
pub const HISTORY_PURGE_PATHS: &str = "Paths to remove";
pub const HISTORY_PURGE_PATHS_PLACEHOLDER: &str = "One path or glob per line";
pub const HISTORY_PURGE_PATH_HELP: &str = "Enter one repository-relative path per line. A glob without a slash, such as .env or *.pem, matches that name in every directory. Add a leading directory, such as config/*.pem, to anchor it. A trailing slash selects a directory.";
pub const HISTORY_PURGE_REFS: &str = "References";
pub const HISTORY_PURGE_ALL_REFS: &str = "All local branches, tags, stash and notes";
pub const HISTORY_PURGE_SELECTED_REFS: &str = "Selected references";
pub const HISTORY_PURGE_REFS_PLACEHOLDER: &str = "One full ref name per line";
pub const HISTORY_PURGE_REF_HELP: &str =
    "Enter one full ref name per line. Remote-tracking refs require an explicit name.";
pub const HISTORY_PURGE_SECRETS: &str = "Literal secrets to redact";
pub const HISTORY_PURGE_SECRETS_PLACEHOLDER: &str = "One literal string per line";
pub const HISTORY_PURGE_SECRET_HELP: &str =
    "Matching bytes in retained files become ***REMOVED***.";
pub const HISTORY_PURGE_KEEP_EMPTY: &str = "Keep commits that become empty";
pub const HISTORY_PURGE_ADD_GITIGNORE: &str = "Add exact paths to the root .gitignore";
pub const HISTORY_PURGE_SIZE_AUDIT: &str = "Find large files in history";
pub const HISTORY_PURGE_SIZE_AUDIT_TITLE: &str = "Largest history blobs";
pub const HISTORY_PURGE_SIZE_AUDIT_EMPTY: &str = "No blobs were found in reachable history.";
pub const fn history_purge_size_unavailable(reason: HistorySizeUnavailable) -> &'static str {
    match reason {
        HistorySizeUnavailable::Repository => {
            "The repository could not be read. Check that its folder still exists and try again."
        }
        HistorySizeUnavailable::Head => {
            "This repository has no commit yet. Make a first commit and try again."
        }
        HistorySizeUnavailable::Path => {
            "A file path in history cannot be shown. Select references without that file."
        }
        HistorySizeUnavailable::ScanLimit => {
            "The history is larger than the audit can scan. Select fewer references."
        }
        HistorySizeUnavailable::Shallow => {
            "This shallow clone lacks older history. Use Fetch full history, then try again."
        }
        HistorySizeUnavailable::Changed => "References changed while the audit ran. Run it again.",
        HistorySizeUnavailable::RemoteSession => {
            "Not available in a remote session. Run the audit where the repository is stored."
        }
    }
}
pub const HISTORY_PURGE_SIZE_APPLY: &str = "Add selected paths";
pub const HISTORY_PURGE_SIZE_FIRST: &str = "first";
pub const HISTORY_PURGE_SIZE_LAST: &str = "last";
pub const HISTORY_PURGE_AT_HEAD: &str = "at HEAD";
pub const HISTORY_PURGE_RETAINED_AT_HEAD: &str = "retained at HEAD under another path";
pub const HISTORY_PURGE_HISTORY_ONLY: &str = "history only";
pub const HISTORY_PURGE_PREVIOUS: &str = "Previous purges";
pub const HISTORY_PURGE_LOAD_PREVIOUS: &str = "Load previous purges";
pub const HISTORY_PURGE_PREVIOUS_EMPTY: &str = "No previous purges";
pub const HISTORY_PURGE_SCANNED: &str = "Commits scanned";
pub const HISTORY_PURGE_REWRITTEN: &str = "Commits rewritten";
pub const HISTORY_PURGE_DROPPED: &str = "Commits dropped";
pub const HISTORY_PURGE_REMOVED: &str = "Blobs removed";
pub const HISTORY_PURGE_REDACTED: &str = "Blobs redacted";
pub const HISTORY_PURGE_SIGNATURES: &str = "Signatures removed";
pub const HISTORY_PURGE_MATCHED_PATHS: &str = "Matched paths";
pub const HISTORY_PURGE_AFFECTED_REFS: &str = "Affected references";
pub const HISTORY_PURGE_REMOTES: &str = "Remote branches that need a force push";
pub const HISTORY_PURGE_NO_REMOTES: &str = "No affected remote-tracking branches.";
pub const HISTORY_PURGE_BACKUP: &str =
    "Backup references remain available until finalization. Purged blobs are still recoverable.";
pub const HISTORY_PURGE_LFS: &str = "Git LFS storage is not removed by this operation.";
pub const HISTORY_PURGE_CONFIRM_LABEL: &str = "Type the repository name to confirm";
pub const HISTORY_PURGE_CONFIRM_PLACEHOLDER: &str = "Repository name";
pub const HISTORY_PURGE_RUNNING: &str = "This purge is running in Background jobs.";
pub const HISTORY_PURGE_RESULT_ID: &str = "Purge ID";
pub const HISTORY_PURGE_UNDO: &str = "Undo";
pub const HISTORY_PURGE_FINALIZE: &str = "Finalize";
pub const HISTORY_PURGE_FINALIZE_WARNING: &str =
    "Finalizing deletes the backup references and prunes the old objects. This cannot be undone.";
pub const HISTORY_PURGE_FINALIZE_CONFIRM: &str = "I understand finalization cannot be undone";
pub const HISTORY_PURGE_FORCE_PUSH_GUIDANCE: &str =
    "Force-push the affected remote branches with the expected remote commit to protect others.";

pub const JOB_PREVIEWING_PURGE: &str = "Previewing history purge";
pub const JOB_PURGING_HISTORY: &str = "Removing from history";
pub const JOB_AUDITING_HISTORY_SIZE: &str = "Auditing history size";
pub const JOB_LISTING_PURGES: &str = "Listing previous purges";
pub const JOB_UNDOING_PURGE: &str = "Undoing history purge";
pub const JOB_FINALIZING_PURGE: &str = "Finalizing history purge";

pub const HISTORY_PURGE_PREVIEW_FAILED: &str = "Could not preview the history purge";
pub const HISTORY_PURGE_PROGRESS_FAILED: &str = "Could not read history purge progress";
pub const HISTORY_PURGE_FAILED: &str = "History purge failed";
pub const HISTORY_PURGE_SIZE_FAILED: &str = "Could not audit the history size";
pub const HISTORY_PURGE_LIST_FAILED: &str = "Could not list previous history purges";
pub const HISTORY_PURGE_UNDO_FAILED: &str = "Could not undo the history purge";
pub const HISTORY_PURGE_FINALIZE_FAILED: &str = "Could not finalize the history purge";
pub const HISTORY_PURGE_DONE: &str = "History purge complete. Backup references were kept.";
pub const HISTORY_PURGE_UNDONE: &str = "History purge undone";
pub const HISTORY_PURGE_FINALIZED: &str = "History purge finalized";
pub const HISTORY_PURGE_REMOVED_REFLOGS: &str =
    "Removed the reflogs of deleted references that named purged content";

pub const REFUSAL_PURGE_NO_NAME: &str = "The repository has no name to confirm";
pub const REFUSAL_PURGE_NO_INPUT: &str = "Enter at least one path or literal secret";
pub const REFUSAL_PURGE_NO_REFS: &str = "Enter at least one reference";
pub const REFUSAL_PURGE_BUSY: &str = "A history purge is already running";
pub const REFUSAL_PURGE_NOT_PREVIEWED: &str = "Preview the changes before running the purge";
pub const REFUSAL_PURGE_NAME_MISMATCH: &str = "The typed name does not match the repository name";
pub const REFUSAL_PURGE_NOT_CONFIRMED: &str = "Confirm that finalization cannot be undone";
pub const REFUSAL_PURGE_PATH_NOT_LITERAL: &str =
    "The file name contains a line break or edge whitespace and cannot be purged from the menu";
pub const REFUSAL_PURGE_NO_PURGE: &str = "There is no history purge to act on";

pub fn history_purge_confirm_hint(name: &str) -> String {
    format!("Type {name} to confirm this history rewrite.")
}

pub fn history_purge_size_estimate(bytes: u64) -> String {
    format!(
        "The listed blobs that are not in the current commit could recover up to {} before \
         compression and retained references. Listed blobs still at HEAD are not counted.",
        super::managed::scaled_bytes(u128::from(bytes))
    )
}

pub fn history_purge_size_row(bytes: u64, location: &str, first: &str, last: &str) -> String {
    format!(
        "{} \u{b7} {location} \u{b7} {HISTORY_PURGE_SIZE_FIRST} {first} \u{b7} {HISTORY_PURGE_SIZE_LAST} {last}",
        super::managed::scaled_bytes(u128::from(bytes))
    )
}

pub fn history_purge_ref_change(ref_name: &str, old: &str, new: &str) -> String {
    format!("{ref_name} {old} \u{2192} {new}")
}

pub fn history_purge_remote(remote: &str, branch: &str, oid: &str) -> String {
    format!("{remote}/{branch} {oid}")
}

pub fn history_purge_previous_row(id: &str, refs: usize, timestamp: i64) -> String {
    format!("{id} \u{b7} {} \u{b7} {timestamp}", super::plural(refs, "ref", "refs"))
}

pub fn history_purge_finalized(finalized: &shared_types::history_purge::PurgeFinalized) -> String {
    let mut lines = vec![HISTORY_PURGE_FINALIZED.to_owned()];
    if !finalized.removed_reflogs.is_empty() {
        let reflogs = finalized.removed_reflogs.join(", ");
        lines.push(format!("{HISTORY_PURGE_REMOVED_REFLOGS}: {reflogs}"));
    }
    lines.extend(finalized.kept_unchecked.iter().cloned());
    shared_types::text_safety::sanitize(&lines.join(". "))
}

pub fn history_purge_paths_remainder(remaining: usize) -> String {
    format!("and {remaining} more")
}

pub fn history_purge_paths(
    report: &shared_types::history_purge::PurgeReport,
) -> Option<(&'static str, Vec<String>)> {
    if report.removed_path_count == 0 {
        return None;
    }
    Some((HISTORY_PURGE_MATCHED_PATHS, report.reported_paths(history_purge_paths_remainder)))
}
