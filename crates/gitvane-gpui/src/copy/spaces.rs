use gitvane_core::space_service::GIT_PUBLISHING_CONSEQUENCE;
use shared_errors::Error;
use shared_types::SpaceRole;
use team_docs::{DeviceId, RecordChange, SpaceId};
use workspace_runtime::live_spaces::SpaceReport;
use workspace_runtime::space_admin::Removal;

use super::DETAIL_SEPARATOR;
use crate::model::{SpaceState, SpaceStep};

pub const SPACE_PAGE_DESCRIPTION: &str = "Share reviews with your team, end-to-end encrypted. \
    The relay stores only encrypted data and cannot read it.";
pub const SPACE_GROUP_DEVICE: &str = "This device";
pub const SPACE_GROUP_SPACES: &str = "Spaces";
pub const SPACE_GROUP_ELSEWHERE: &str = "Spaces of your account that this device cannot open";
pub const SPACE_ELSEWHERE_LINE: &str =
    "Join it with an admission code from another device, or open it with the recovery code.";
pub const SPACE_NONE: &str = "This device has no space yet.";
pub const SPACE_UNAVAILABLE: &str = "Team spaces are not available in this build.";
pub const SPACE_ACCOUNT_TITLE: &str = "GitVane account";
pub const SPACE_FINGERPRINT_TITLE: &str = "Fingerprint of this device";
pub const SPACE_OPEN_ACCOUNTS: &str = "Open accounts";
pub const SPACE_OPEN_PAGE: &str = "Open team space";
pub const SPACE_CREATE: &str = "Create space";
pub const SPACE_JOIN: &str = "Join space";
pub const SPACE_ADD_DEVICE: &str = "Add member or device";
pub const SPACE_NEW_RECOVERY: &str = "New recovery code";
pub const SPACE_REMOVE_DEVICE: &str = "Remove device";
pub const SPACE_REMOVE_MEMBER: &str = "Remove member";
pub const SPACE_DELETE: &str = "Delete space";
pub const SPACE_LEAVE: &str = "Leave space";
pub const SPACE_DELETE_OR_LEAVE: &str = "Delete or leave space";
pub const SPACE_USE_RECOVERY: &str = "Use recovery code";
pub const SPACE_RETRY: &str = "Try again";
pub const SPACE_MARK_SEEN: &str = "Mark as seen";
pub const SPACE_BADGE_THIS_DEVICE: &str = "This device";
pub const SPACE_BADGE_YOURS: &str = "Yours";
pub const SPACE_LINK_GROUP: &str = "Team space";
pub const SPACE_LINK: &str = "Link to a space";
pub const SPACE_UNLINK: &str = "Unlink";
pub const SPACE_ALLOW_GIT: &str = "Publish through Git again";
pub const SPACE_NOT_LINKED: &str = "Reviews of this repository stay on this device.";
pub const SPACE_LINK_NEEDS_SPACE: &str =
    "Create or join a space in Settings, Team space, to share the reviews of this repository.";
pub const SPACE_UNLINKED: &str =
    "This repository was unlinked. Reviews that were shared stay out of Git until you allow it.";
pub const SPACE_LINKED_LINE: &str =
    "All branch reviews and local pull request reviews are shared with every member.";

pub const SPACE_LABEL_FIELD: &str = "Name of this device";
pub const SPACE_LABEL_PLACEHOLDER: &str = "Work laptop";
pub const SPACE_DEVICE_CODE_FIELD: &str = "Device code of the new device";
pub const SPACE_ADMISSION_FIELD: &str = "Admission code from the inviting member";
pub const SPACE_RECOVERY_FIELD: &str = "Recovery code";
pub const SPACE_CODE_PLACEHOLDER: &str = "Paste the code";
pub const SPACE_OWN_CODE: &str = "Device code of this device";
pub const SPACE_ADMISSION_CODE: &str = "Admission code, shown only once";
pub const SPACE_RECOVERY_CODE: &str = "Recovery code, shown only once";
pub const SPACE_COPY_CODE: &str = "Copy code";
pub const SPACE_YOUR_FINGERPRINT: &str = "Your fingerprint. The other side compares it.";
pub const SPACE_INVITER_FINGERPRINT: &str = "Fingerprint of the inviting device";
pub const SPACE_NEW_FINGERPRINT: &str = "Fingerprint of the new device";
pub const SPACE_WORKING: &str = "Working";
pub const SPACE_NEXT: &str = "Continue";
pub const SPACE_DONE: &str = "Done";
pub const SPACE_NO_RECOVERY: &str = "Continue without a code";
pub const SPACE_ADMIT: &str = "Create admission code";

pub const SPACE_CONFIRM_COMPARED: &str =
    "I compared the fingerprint over another channel and it is the same";
pub const SPACE_CONFIRM_SAVED: &str = "I saved the recovery code in a safe place";
pub const SPACE_CONFIRM_LINK: &str = "I read this and want to share the reviews";

const SPACE_CREATE_TEXT: &str =
    "The members of the space see this name. You get a recovery code in the next step.";
const SPACE_JOIN_NAME_TEXT: &str = "The members of the space see this name.";
const SPACE_JOIN_CODE_TEXT: &str = "Send the device code to a member who is an admin. The member \
    compares your fingerprint and sends you an admission code.";
const SPACE_JOIN_CONFIRM_TEXT: &str = "Compare the fingerprint with the inviting member over \
    another channel, for example a call. Nothing is stored until you confirm.";
const SPACE_JOIN_REPLACE_TEXT: &str = "This device already has this space. Joining again replaces \
    the device list it trusts now. Continue only if a member told you over another channel that \
    the space needs it.";
const SPACE_ADD_DEVICE_TEXT: &str = "The new device shows its device code under Settings, Team \
    space, Join space.";
const SPACE_ADMIT_TEXT: &str = "Compare the fingerprint with the new device over another channel. \
    Every new device can read the whole history of the space, also deleted comments.";
const SPACE_ADMITTED_TEXT: &str = "Send this code to the new device. It works once. The new device \
    shows a fingerprint before it joins: tell its owner to compare it with yours.";
const SPACE_RECOVERY_TEXT: &str = "Without this code the space is lost when all your devices are \
    lost. The code does not replace your GitVane account: without the account the relay refuses \
    the space. The new code replaces any earlier code, and your admin devices report each use.";
const SPACE_RECOVERY_FORCED_TEXT: &str = "This device joined the space. The code you used must be \
    replaced now. ";
const SPACE_RECOVER_TEXT: &str =
    "The code opens the space on this device. You get a new recovery code afterwards.";
const SPACE_RECOVER_NAME_TEXT: &str = "The recovery code opens this space. This device joins as \
    an admin and the members see that the code was used.";
const SPACE_REMOVE_MEMBER_TEXT: &str = "Every device of this member is removed and their account \
    loses access at the relay. What was already shared stays readable for them.";
const SPACE_REMOVE_OWN_TEXT: &str = "This device of yours is removed and cannot read anything new. \
    If it is still signed in, disconnect it from your GitVane account too. What was already \
    shared stays readable for it.";
const SPACE_REMOVE_FOREIGN_TEXT: &str = "Only this device is removed. While its owner stays a \
    member, it keeps its relay access and can still fetch encrypted data, but not read anything \
    new. What was already shared stays readable for it.";
const SPACE_DELETE_TEXT: &str = "The space is deleted at the relay for every member. This device \
    forgets its copy and its repository links. Reviews stay on this device.";
const SPACE_LEAVE_TEXT: &str = "This device forgets its copy of the space and its repository \
    links. Reviews stay on this device. If your account is still a member, an admin has to remove \
    it first.";
const SPACE_DELETE_UNKNOWN_TEXT: &str = "If your account owns the space, it is deleted at the \
    relay for every member. This device forgets its copy and its repository links. Reviews stay \
    on this device.";
const SPACE_LINK_TEXT: &str = "All branch reviews and local pull request reviews of this \
    repository, also the existing ones, will be shared with every member of the space.";
const SPACE_UNLINK_TEXT: &str = "New reviews are no longer shared. Members keep what they already \
    have. Reviews that were shared stay out of Git until you allow it.";
pub const SPACE_CLONES_TEXT: &str = "Reviews of clones with the same history have the same names. \
    Continue only if none of these must stay out of the space:";

pub const JOB_SPACE_LOADING: &str = "Loading team spaces";
pub const JOB_SPACE_LINK_LOADING: &str = "Reading the space link";
pub const JOB_SPACE_WORK: &str = "Updating the team space";
pub const JOB_SPACE_SYNC: &str = "Syncing the team space";
pub const JOB_SPACE_SYNCED: &str = "Synced reviews with the team space";
pub const SPACE_LOAD_FAILED: &str = "A team space could not be read";
pub const SPACE_WORK_FAILED: &str = "The team space could not be updated";
pub const SPACE_RECOVERY_PENDING: &str = "The recovery code must be replaced";
pub const SPACE_RECOVERY_PENDING_DETAIL: &str =
    "It was used to open the space. Create a new code now; the used one may still work.";
const SPACE_CUT_NOT_CONFIRMED: &str = "The relay has not confirmed yet that the access is cut";
const SPACE_CUT_REFUSED: &str = "The relay did not cut the access. A device that is signed in can only be disconnected by its owner";
const SPACE_REWOUND: &str = "The relay lost entries; they were sent again";
const SPACE_CHANGED_BY_RECOVERY: &str = "the recovery code";
const SPACE_RECOVERY_CHANGED: &str = "the recovery code was changed";

const SPACE_SHORT_ID_CHARS: usize = 8;
const SPACE_FINGERPRINT_GROUP: usize = 4;

pub fn space_short_id(space: SpaceId) -> String {
    space.to_hex().chars().take(SPACE_SHORT_ID_CHARS).collect()
}

pub fn space_name(space: SpaceId) -> String {
    format!("Space {}", space_short_id(space))
}

pub fn space_fingerprint(device: DeviceId) -> String {
    let fingerprint: Vec<char> = device.fingerprint().chars().collect();
    let groups: Vec<String> =
        fingerprint.chunks(SPACE_FINGERPRINT_GROUP).map(|group| group.iter().collect()).collect();
    groups.join(" ")
}

pub const fn space_state_label(state: SpaceState) -> &'static str {
    match state {
        SpaceState::Waiting => "Waiting",
        SpaceState::Synced => "Synced",
        SpaceState::Busy => "Busy",
        SpaceState::Failed => "Error",
    }
}

pub const fn space_role_label(role: SpaceRole) -> &'static str {
    match role {
        SpaceRole::Admin => "Admin",
        SpaceRole::Writer => "Member",
        SpaceRole::Recovery => "Recovery code",
    }
}

pub const fn space_delete_label(owner: Option<bool>) -> &'static str {
    match owner {
        Some(true) => SPACE_DELETE,
        Some(false) => SPACE_LEAVE,
        None => SPACE_DELETE_OR_LEAVE,
    }
}

pub fn space_summary(devices: usize, repositories: usize, recovery_code: bool) -> String {
    let recovery = if recovery_code { "recovery code set" } else { "no recovery code" };
    [
        format!("Devices: {devices}"),
        format!("linked repositories: {repositories}"),
        recovery.to_owned(),
    ]
    .join(DETAIL_SEPARATOR)
}

pub const SPACE_SEAT_NEW_MEMBER: &str = "New member";
pub const SPACE_SEAT_OWN_DEVICE: &str = "My own device. It may admit and remove devices.";

pub fn space_seat_same_member(label: &str, device: DeviceId) -> String {
    format!("Another device of the member with \"{label}\" ({})", device.fingerprint())
}

pub fn space_unknown_clone(path: &str) -> String {
    format!("{path} (could not be checked)")
}

pub fn space_delete_field(space: SpaceId) -> String {
    format!("Type {} to confirm", space_short_id(space))
}

pub fn space_moves_from(space: SpaceId) -> String {
    format!(
        "This repository was linked to {} before. Its reviews, also those of that space, will be \
        shared with the members of the new space.",
        space_name(space)
    )
}

pub const fn space_step_title(step: &SpaceStep) -> &'static str {
    match step {
        SpaceStep::Create => SPACE_CREATE,
        SpaceStep::JoinName | SpaceStep::JoinCode { .. } | SpaceStep::JoinConfirm { .. } => {
            SPACE_JOIN
        }
        SpaceStep::AddDevice { .. } | SpaceStep::Admit { .. } | SpaceStep::Admitted { .. } => {
            SPACE_ADD_DEVICE
        }
        SpaceStep::RecoveryCode { .. } => SPACE_NEW_RECOVERY,
        SpaceStep::RecoverCode { .. } | SpaceStep::RecoverName { .. } => SPACE_USE_RECOVERY,
        SpaceStep::Remove { removal, .. } => match removal {
            Removal::Device(_) => SPACE_REMOVE_DEVICE,
            Removal::MemberOf(_) => SPACE_REMOVE_MEMBER,
        },
        SpaceStep::Delete { owner, .. } => space_delete_label(*owner),
        SpaceStep::Link { .. } => SPACE_LINK,
        SpaceStep::Unlink { .. } => SPACE_UNLINK,
        SpaceStep::AllowGit { .. } => SPACE_ALLOW_GIT,
    }
}

pub fn space_step_text(step: &SpaceStep) -> String {
    let text = match step {
        SpaceStep::Create => SPACE_CREATE_TEXT,
        SpaceStep::JoinName => SPACE_JOIN_NAME_TEXT,
        SpaceStep::JoinCode { .. } => SPACE_JOIN_CODE_TEXT,
        SpaceStep::JoinConfirm { replaces_stored: true, .. } => {
            return format!("{SPACE_JOIN_REPLACE_TEXT} {SPACE_JOIN_CONFIRM_TEXT}");
        }
        SpaceStep::JoinConfirm { .. } => SPACE_JOIN_CONFIRM_TEXT,
        SpaceStep::AddDevice { .. } => SPACE_ADD_DEVICE_TEXT,
        SpaceStep::Admit { .. } => SPACE_ADMIT_TEXT,
        SpaceStep::Admitted { .. } => SPACE_ADMITTED_TEXT,
        SpaceStep::RecoveryCode { forced: true, .. } => {
            return format!("{SPACE_RECOVERY_FORCED_TEXT}{SPACE_RECOVERY_TEXT}");
        }
        SpaceStep::RecoveryCode { .. } => SPACE_RECOVERY_TEXT,
        SpaceStep::RecoverCode { .. } => SPACE_RECOVER_TEXT,
        SpaceStep::RecoverName { .. } => SPACE_RECOVER_NAME_TEXT,
        SpaceStep::Remove { removal, label, own, .. } => {
            let text = match (removal, own) {
                (Removal::MemberOf(_), _) => SPACE_REMOVE_MEMBER_TEXT,
                (_, true) => SPACE_REMOVE_OWN_TEXT,
                (_, false) => SPACE_REMOVE_FOREIGN_TEXT,
            };
            return format!("\"{label}\": {text}");
        }
        SpaceStep::Delete { owner: Some(true), .. } => SPACE_DELETE_TEXT,
        SpaceStep::Delete { owner: Some(false), .. } => SPACE_LEAVE_TEXT,
        SpaceStep::Delete { owner: None, .. } => SPACE_DELETE_UNKNOWN_TEXT,
        SpaceStep::Link { .. } => SPACE_LINK_TEXT,
        SpaceStep::Unlink { .. } => SPACE_UNLINK_TEXT,
        SpaceStep::AllowGit { .. } => GIT_PUBLISHING_CONSEQUENCE,
    };
    text.to_owned()
}

pub fn space_sync_failed(space: SpaceId) -> String {
    format!("{} could not be synced", space_name(space))
}

pub fn space_device_removed(space: SpaceId) -> String {
    format!("This device was removed from {}", space_name(space))
}

pub const SPACE_DEVICE_REMOVED_STEP: &str = "It gets nothing new. Ask an admin to add it again \
    with a new device code, or leave the space in Settings. Your reviews stay on this device.";

pub fn space_account_refused(space: SpaceId) -> String {
    format!("Your GitVane account has no access to {}", space_name(space))
}

pub const SPACE_ACCOUNT_REFUSED_STEP: &str =
    "Ask an admin to add you again, or sign in with the account that is a member.";

pub fn space_stopped(space: SpaceId) -> String {
    format!("{} is no longer synced on this device", space_name(space))
}

pub fn space_attention(space: SpaceId) -> String {
    format!("{} needs attention", space_name(space))
}

pub fn space_list_changed(space: SpaceId) -> String {
    format!("The device list of {} changed", space_name(space))
}

pub fn space_removal_open(label: &str) -> String {
    format!("\"{label}\" was removed, but its relay access is not cut")
}

pub fn space_cut_lines(refused: Option<&Error>, pending: Option<&Error>) -> Vec<String> {
    let refused = refused.map(|error| format!("{SPACE_CUT_REFUSED}: {error}"));
    let pending = pending.map(|error| format!("{SPACE_CUT_NOT_CONFIRMED}: {error}"));
    refused.into_iter().chain(pending).collect()
}

pub fn space_held_line(held: &[String]) -> Option<String> {
    (!held.is_empty()).then(|| format!("Reviews that could not be sent yet: {}", held.len()))
}

pub fn space_report_lines(report: &SpaceReport) -> Vec<String> {
    let pulled = &report.outcome.pulled;
    let mut lines = space_cut_lines(report.access_refused.as_ref(), report.access_pending.as_ref());
    lines.extend(space_held_line(&report.outcome.held));
    if pulled.rewound {
        lines.push(SPACE_REWOUND.to_owned());
    }
    let overdue = pulled.overdue_records + pulled.overdue_gaps;
    if overdue > 0 {
        lines.push(format!("Entries that miss data for a long time: {overdue}"));
    }
    for device in &pulled.foreign_records {
        lines.push(format!("Refused a device list signed by {}", device.fingerprint()));
    }
    for (_, device) in &pulled.reused_operations {
        lines.push(format!("Refused conflicting edits of device {}", device.fingerprint()));
    }
    lines
}

pub fn space_change_line(change: &RecordChange) -> String {
    let signer = if change.signed_by_recovery {
        SPACE_CHANGED_BY_RECOVERY.to_owned()
    } else {
        change.signer.fingerprint()
    };
    let mut line = format!("Changed by {signer}");
    if change.recovery_changed {
        line.push_str(&format!(", {SPACE_RECOVERY_CHANGED}"));
    }
    for device in &change.removed {
        line.push_str(&format!(", removed \"{}\"", device.label));
    }
    line
}
