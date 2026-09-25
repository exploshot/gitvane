use shared_types::{MergeOutcome, MergeStatus};

const MERGED: &str = "merged";
const CONFLICTED: &str = "conflicted";
const PAUSED: &str = "paused";
const UP_TO_DATE: &str = "up_to_date";
const ABORTED: &str = "aborted";

pub fn render(outcome: &MergeOutcome) -> String {
    let status = match outcome.status {
        MergeStatus::Merged => MERGED,
        MergeStatus::Conflicted => CONFLICTED,
        MergeStatus::Paused => PAUSED,
        MergeStatus::UpToDate => UP_TO_DATE,
        MergeStatus::Aborted => ABORTED,
    };
    format!("{status} {}\n", outcome.head_oid)
}
