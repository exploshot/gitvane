use shared_types::{MergeOutcome, MergeStatus};

const MERGED: &str = "merged";
const CONFLICTED: &str = "conflicted";
const PAUSED: &str = "paused";
const UP_TO_DATE: &str = "up_to_date";
const ABORTED: &str = "aborted";
const MERGE_DISCARD_RESTORE_LIMIT: &str = "restoring this does not resume the merge: the merge head, merge message and conflict stages are not kept, only the files and ordinary staged changes\n";

pub fn render(outcome: &MergeOutcome) -> String {
    let status = match outcome.status {
        MergeStatus::Merged => MERGED,
        MergeStatus::Conflicted => CONFLICTED,
        MergeStatus::Paused => PAUSED,
        MergeStatus::UpToDate => UP_TO_DATE,
        MergeStatus::Aborted => ABORTED,
    };
    let mut output = format!("{status} {}\n", outcome.head_oid);
    if let Some(changes) = &outcome.local_changes {
        output.push_str(&super::switch::local_changes(changes));
    }
    if outcome.cleanup.branch_deleted {
        output.push_str("merged branch deleted\n");
    }
    if let Some(path) = &outcome.cleanup.worktree_removed {
        output.push_str(&format!("worktree removed: {}\n", super::sanitize(path)));
    }
    if let Some(reason) = &outcome.cleanup.skipped_reason {
        output.push_str(&format!("cleanup skipped: {reason}\n"));
    }
    output.push_str(&super::discard_note(&outcome.discard));
    if outcome.discard.discard_id.is_some() && status == ABORTED {
        output.push_str(MERGE_DISCARD_RESTORE_LIMIT);
    }
    output.push_str(&super::merge_cleanup_recovery(&outcome.cleanup.cleanup_recovery));
    output
}
