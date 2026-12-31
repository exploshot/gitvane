use super::SWITCH_DIALOG_IGNORED_HINT;

use shared_errors::{SwitchMutationRefusal, render_conflict_location};
use shared_types::SwitchReturnStatus;

use crate::model::short_oid;

pub fn switch_refusal_detail(reason: &SwitchMutationRefusal) -> String {
    match reason {
        SwitchMutationRefusal::FilesInTheWay { ignored, .. } if !ignored.is_empty() => {
            super::switch_ignored_in_way(
                render_conflict_location(ignored),
                SWITCH_DIALOG_IGNORED_HINT,
            )
        }
        SwitchMutationRefusal::FilesInTheWay { tracked, untracked, ignored, .. } => {
            let paths: Vec<String> =
                tracked.iter().chain(untracked).chain(ignored).cloned().collect();
            super::switch_changes_in_way(render_conflict_location(&paths))
        }
        SwitchMutationRefusal::UntrackedConsentRequired { .. } => {
            super::SWITCH_UNTRACKED_CONSENT_REQUIRED.to_owned()
        }
        other => other.to_string(),
    }
}

pub fn local_changes_detail(returned: &shared_types::SwitchReturnOutcome) -> String {
    let stash = short_oid(&returned.stash_oid);
    let mut line = match returned.status {
        SwitchReturnStatus::Applied => super::SWITCH_RETURN_APPLIED.to_owned(),
        SwitchReturnStatus::AppliedEntryKept => super::switch_return_entry_kept(stash),
        SwitchReturnStatus::Kept => super::switch_return_kept(stash),
    };
    if let Some(detail) = &returned.detail {
        line.push_str(": ");
        line.push_str(detail);
    }
    line
}
