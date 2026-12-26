use gitvane_core::space_service::{
    GIT_PUBLISHING_CONSEQUENCE, LINK_CONSEQUENCE, SpaceAccountName, SpaceDeletion,
};
use shared_errors::Error;
use shared_types::SpaceRole;
use team_docs::{DeviceId, RecordChange, SpaceId};
use workspace_runtime::space_admin::{AccessCut, AdminOutcome, Removal};
use workspace_runtime::space_replica::{PullOutcome, TakenVersion};

use super::{CANCEL, DETAIL_SEPARATOR};
use crate::model::{SpaceState, SpaceStep};

pub const SPACE_PAGE_DESCRIPTION: &str = "Share reviews and programmes with your team, \
    end-to-end encrypted. The relay stores only encrypted data and cannot read it.";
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
pub const SPACE_DELETE_OR_LEAVE: &str = "Delete or leave space";
pub const SPACE_USE_RECOVERY: &str = "Use recovery code";
pub const SPACE_TAKE_VERSION: &str = "Take the space's version";
pub const SPACE_CONFLICT_LINE: &str =
    "Your copy of this review and the version of the space cannot be brought together.";
pub const SPACE_VERSION_TAKEN: &str = "took the version of the space";
pub const SPACE_DROP_TRUST: &str = "Drop manual trust";
pub const SPACE_TRUSTED_LINE: &str =
    "Removed from the space, but still trusted by hand in a linked repository.";
pub const SPACE_REMOVED_MEMBER: &str = "removed member";
pub const SPACE_RETRY: &str = "Try again";
pub const SPACE_MARK_SEEN: &str = "Mark as seen";
pub const SPACE_BADGE_YOURS: &str = "Yours";
pub const SPACE_LINK_GROUP: &str = "Team space";
pub const SPACE_LINK: &str = "Link to a space";
pub const SPACE_LINK_OPEN: &str = "Link the open repository to a space";
pub const SPACE_UNLINK: &str = "Unlink";
pub const SPACE_ALLOW_GIT: &str = "Publish through Git again";
pub const SPACE_NOT_LINKED: &str = "Reviews and programmes of this repository stay on this device.";
pub const SPACE_LINK_NEEDS_SPACE: &str =
    "Create or join a space in Settings, Team space, to share the reviews of this repository.";
pub const SPACE_UNLINKED: &str =
    "This repository was unlinked. Reviews that were shared stay out of Git until you allow it.";
pub const SPACE_SHARE_PROGRAMMES: &str = "Share programmes";
pub const SPACE_WITHDRAW_PROGRAMMES: &str = "Stop sharing programmes";
pub const SPACE_NOTES_ELSEWHERE: &str = "Notes on code are not shared from this repository: \
    another clone with the same history owns them.";
pub const SPACE_LINKED_LINE: &str = "All branch reviews, local pull request reviews and programmes \
    (title, goal, groups, steps, pull request state) are shared with every member. Notes on code \
    are shared with every member too, once the repository is linked again if it was linked before \
    notes on code existed.";
pub const SPACE_LINKED_REVIEWS_LINE: &str = "All branch reviews and local pull request reviews are \
    shared with every member. Programmes are not shared. Notes on code are shared with every \
    member too, once the repository is linked again if it was linked before notes on code existed.";
pub const SPACE_PROGRAMMES_HELD: &str = "programmes are not shared yet";
pub const SPACE_PROGRAMMES_QUESTION: &str = "Members can also see the programmes of the \
    repositories you linked: title, goal, groups, pull request titles and links, steps, \
    dependencies and pull request state. Nothing of them is sent until you share them. Removing \
    this message from the message list means no; closing the notification does not. You can share \
    them later in the settings of a linked repository.";
pub const SPACE_FULL: &str = "the space is full, and only its owner can make room";
pub const SPACE_FULL_STEP: &str = "Changes from this device are not sent for now; changes of others \
    still arrive. A device of the account that owns the space makes room as soon as a change of \
    its own no longer fits. Ask the owner to open GitVane there and to add a comment or change a \
    programme.";

pub const SPACE_YOUR_FINGERPRINT: &str =
    "Your fingerprint: tell it to the other side over another channel (a call, in person)";
pub const SPACE_WORKING: &str = "Working";
pub const SPACE_CLONES_TEXT: &str = "Reviews of clones with the same history have the same names. \
    Continue only if none of these must stay out of the space:";
pub const SPACE_SEAT_NEW_MEMBER: &str = "New member";
pub const SPACE_SEAT_OWN_DEVICE: &str = "My own device. It may admit and remove devices.";

pub const JOB_SPACE_LOADING: &str = "Loading team spaces";
pub const JOB_SPACE_LINK_LOADING: &str = "Reading the space link";
pub const JOB_SPACE_WORK: &str = "Updating the team space";
pub const JOB_SPACE_SYNC: &str = "Syncing the team space";
pub const JOB_SPACE_SYNCED: &str = "Synced reviews with the team space";
pub const SPACE_LOAD_FAILED: &str = "A team space could not be read";
pub const SPACE_WORK_FAILED: &str = "The team space could not be updated";
pub const SPACE_NOTHING_CHOSEN: &str = "Choose one of the options first";
pub const SPACE_SYNC_FAILED: &str = "the sync failed";
pub const SPACE_ATTENTION: &str = "not everything is finished";
pub const SPACE_LIST_CHANGED: &str = "the device list changed";
pub const SPACE_DEVICE_REMOVED: &str = "this device was removed";
pub const SPACE_ACCOUNT_REFUSED: &str = "your GitVane account has no access";
pub const SPACE_RECOVERY_PENDING: &str = "the recovery code must be replaced";
pub const SPACE_RECOVERY_USED: &str =
    "It was used to open the space. Create a new code now; the used one may still work.";
pub const SPACE_WITHOUT_CODE: &str = "the space was created, but it has no recovery code";
pub const SPACE_DIALOG_OPEN: &str =
    "Another team space dialog is open. Finish or close it, then try again.";
pub const SPACE_DEVICE_REMOVED_STEP: &str = "It gets nothing new. Ask an admin to add it again \
    with a new device code, or leave the space in Settings. Your reviews stay on this device.";
pub const SPACE_ACCOUNT_REFUSED_STEP: &str =
    "Ask an admin to add you again, or sign in with the account that is a member.";

const NEXT: &str = "Continue";
const DONE: &str = "Done";
const LABEL_FIELD: (&str, &str) = ("Name of this device", "Work laptop");
const CODE_PLACEHOLDER: &str = "Paste the code";
const COMPARED: &str = "I compared the fingerprint over another channel and it is the same";
const REPLACES_STORED: &str = "This device already has this space. Joining again replaces the \
    device list it trusts now. Continue only if a member told you over another channel that the \
    space needs it. ";
const CODE_WAS_USED: &str =
    "This device joined the space. The code you used must be replaced now. ";
const DEVICE_FORGETS: &str = "This device forgets its copy and its repository links. Reviews stay \
    on this device.";
const NO_NEW_CODE: &str = "Continue without a new code";
const REMOVES_MEMBER: &str = "Every device of this member is removed and their account loses \
    access at the relay.";
const REMOVES_OWN_DEVICE: &str = "This device of yours is removed and cannot read anything new. \
    If it is still signed in, disconnect it from your GitVane account too.";
const REMOVES_FOREIGN_DEVICE: &str = "Only this device is removed. While its owner stays a \
    member, it keeps its relay access and can still fetch encrypted data, but not read anything \
    new.";
const DELETES_EVERYWHERE: &str =
    "Your account owns the space: it is deleted at the relay for every member.";
const LEAVES: &str = "Your account does not own the space: it leaves, and none of your devices \
    can sync the space any more. The other members keep it.";
const DELETES_COPY: &str = "Your account has no such space at the relay: only the copy on this \
    device is deleted.";
const SHORT_ID_CHARS: usize = 8;
const FINGERPRINT_GROUP: usize = 4;

pub struct SpaceStepText {
    pub title: &'static str,
    pub text: String,
    pub cancel: &'static str,
    pub submit: &'static str,
    pub shown: &'static str,
    pub field: Option<(String, &'static str)>,
    pub confirm: Option<&'static str>,
}

fn step(title: &'static str, submit: &'static str) -> SpaceStepText {
    SpaceStepText {
        title,
        text: String::new(),
        cancel: CANCEL,
        submit,
        shown: "",
        field: None,
        confirm: None,
    }
}

impl SpaceStepText {
    fn text(self, text: impl Into<String>) -> Self {
        Self { text: text.into(), ..self }
    }

    fn field(self, (label, placeholder): (&str, &'static str)) -> Self {
        Self { field: Some((label.to_owned(), placeholder)), ..self }
    }

    fn shown(self, shown: &'static str) -> Self {
        Self { shown, ..self }
    }

    fn confirm(self, line: &'static str) -> Self {
        Self { confirm: Some(line), ..self }
    }
}

pub fn space_step(of: &SpaceStep) -> SpaceStepText {
    match of {
        SpaceStep::Create => step(SPACE_CREATE, SPACE_CREATE)
            .text("The members see this name. You get a recovery code in the next step.")
            .field(LABEL_FIELD),
        SpaceStep::JoinName => step(SPACE_JOIN, NEXT)
            .text(
                "You need an invitation: a member of the space who is an admin gives you a code \
                in a later step. The members see this name.",
            )
            .field(LABEL_FIELD),
        SpaceStep::JoinCode { .. } => step(SPACE_JOIN, NEXT)
            .text(
                "Send the device code to a member who is an admin. The member compares your \
                fingerprint and sends you an admission code.",
            )
            .shown("Device code of this device")
            .field(("Admission code from the inviting member", CODE_PLACEHOLDER)),
        SpaceStep::JoinConfirm { replaces_stored, .. } => step(SPACE_JOIN, SPACE_JOIN)
            .text(format!(
                "{}Compare the fingerprint with the inviting member over another channel, for \
                example a call. Nothing is stored until you confirm.",
                if *replaces_stored { REPLACES_STORED } else { "" }
            ))
            .shown("Fingerprint of the inviting device")
            .confirm(COMPARED),
        SpaceStep::AddDevice { .. } => step(SPACE_ADD_DEVICE, NEXT)
            .text("The new device shows its code under Settings, Team space, Join space.")
            .field(("Device code of the new device", CODE_PLACEHOLDER)),
        SpaceStep::Admit { .. } => step(SPACE_ADD_DEVICE, "Create admission code")
            .text(
                "Compare the fingerprint with the new device over another channel. Every new \
                device can read the whole history of the space, also deleted comments.",
            )
            .shown("Fingerprint of the new device")
            .confirm(COMPARED),
        SpaceStep::Admitted { .. } => step(SPACE_ADD_DEVICE, DONE)
            .text(
                "Send this code to the new device. It works once. The new device shows a \
                fingerprint before it joins: tell its owner to compare it with yours.",
            )
            .shown("Admission code, shown only once"),
        SpaceStep::RecoveryCode { forced, .. } => {
            SpaceStepText { cancel: NO_NEW_CODE, ..step(SPACE_NEW_RECOVERY, DONE) }
                .text(format!(
                    "{}Without this code the space is lost when all your devices are lost. The \
                    code does not replace your GitVane account: without the account the relay \
                    refuses the space. The new code replaces any earlier code, and your admin \
                    devices report each use.",
                    if *forced { CODE_WAS_USED } else { "" }
                ))
                .shown("Recovery code, shown only once")
                .confirm("I saved the recovery code in a safe place")
        }
        SpaceStep::RecoverCode { .. } => step(SPACE_USE_RECOVERY, NEXT)
            .text("The code opens the space on this device. You get a new code afterwards.")
            .field(("Recovery code", CODE_PLACEHOLDER)),
        SpaceStep::RecoverName => step(SPACE_USE_RECOVERY, NEXT)
            .text("This device joins as an admin and the members see that the code was used.")
            .field(LABEL_FIELD),
        SpaceStep::Remove { removal, label, own, .. } => {
            let (title, consequence) = match (removal, own) {
                (Removal::MemberOf(_), _) => (SPACE_REMOVE_MEMBER, REMOVES_MEMBER),
                (Removal::Device(_), true) => (SPACE_REMOVE_DEVICE, REMOVES_OWN_DEVICE),
                (Removal::Device(_), false) => (SPACE_REMOVE_DEVICE, REMOVES_FOREIGN_DEVICE),
            };
            step(title, title).text(format!(
                "{label}: {consequence} What was already shared stays readable there."
            ))
        }
        SpaceStep::Delete { space, deletion } => {
            let (title, consequence) = match deletion {
                SpaceDeletion::Everywhere => ("Delete space", DELETES_EVERYWHERE),
                SpaceDeletion::Membership => ("Leave space", LEAVES),
                SpaceDeletion::LocalCopy => ("Delete the local copy", DELETES_COPY),
            };
            step(title, title)
                .text(format!("{consequence} {DEVICE_FORGETS}"))
                .field((format!("Type {} to confirm", space_short_id(*space)).as_str(), ""))
        }
        SpaceStep::TakeVersion { scope, .. } => {
            step(SPACE_TAKE_VERSION, SPACE_TAKE_VERSION).text(format!(
                "{scope}: your copy is replaced by the version of the space, made of what was \
                published to it first. Comments of yours that are not in the space leave the \
                review. Your copy is kept in a file first, and the message list names that file."
            ))
        }
        SpaceStep::DropTrust { label, .. } => {
            step(SPACE_DROP_TRUST, SPACE_DROP_TRUST).text(format!(
                "{label}: its manual trust is dropped in the repositories linked to this space."
            ))
        }
        SpaceStep::Link { moves_from, clones, .. } => {
            let link = step(SPACE_LINK, SPACE_LINK).text(LINK_CONSEQUENCE);
            if moves_from.is_some() || !clones.is_empty() {
                link.confirm(
                    "I read this and want to share the reviews, programmes and notes on code",
                )
            } else {
                link
            }
        }
        SpaceStep::Unlink { allow_git: true, .. } => {
            step(SPACE_ALLOW_GIT, SPACE_ALLOW_GIT).text(GIT_PUBLISHING_CONSEQUENCE)
        }
        SpaceStep::Unlink { .. } => step(SPACE_UNLINK, SPACE_UNLINK).text(
            "New reviews are no longer shared. Members keep what they already have. Reviews that \
            were shared stay out of Git until you allow it.",
        ),
    }
}

pub fn space_short_id(space: SpaceId) -> String {
    space.to_hex().chars().take(SHORT_ID_CHARS).collect()
}

pub fn space_name(space: SpaceId) -> String {
    format!("Space {}", space_short_id(space))
}

pub fn space_fingerprint(device: DeviceId) -> String {
    let fingerprint: Vec<char> = device.fingerprint().chars().collect();
    let groups: Vec<String> =
        fingerprint.chunks(FINGERPRINT_GROUP).map(|group| group.iter().collect()).collect();
    groups.join(" ")
}

pub fn space_account_name(account: &SpaceAccountName) -> String {
    format!("Relay says: {} account {}", account.provider, account.subject)
}

pub fn space_device_line(device: DeviceId, account: Option<String>) -> String {
    let fingerprint = space_fingerprint(device);
    match account {
        Some(account) => format!("{fingerprint}{DETAIL_SEPARATOR}{account}"),
        None => fingerprint,
    }
}

pub fn space_version_taken(taken: &TakenVersion) -> String {
    let mut lines = vec![format!("Your earlier copy is kept in {}", taken.copy.display())];
    lines.extend(taken.refused.iter().map(|device| {
        format!("Still refused: conflicting edits of device {}", device.fingerprint())
    }));
    if taken.dropped > 0 {
        lines.push(super::plural(
            taken.dropped,
            "earlier entry is not part of this version",
            "earlier entries are not part of this version",
        ));
    }
    lines.join("\n")
}

pub fn space_device(label: &str, device: DeviceId) -> String {
    format!("\"{label}\" ({})", device.fingerprint())
}

pub fn space_seat_same_member(label: &str, device: DeviceId) -> String {
    format!("Another device of the member with {}", space_device(label, device))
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

pub fn space_summary(devices: usize, repositories: usize, recovery_code: bool) -> String {
    let recovery = if recovery_code { "recovery code set" } else { "no recovery code" };
    format!(
        "Devices: {devices}{DETAIL_SEPARATOR}linked repositories: \
        {repositories}{DETAIL_SEPARATOR}{recovery}"
    )
}

pub fn space_unknown_clone(path: &str) -> String {
    format!("{path} (could not be checked)")
}

pub fn space_moves_from(space: SpaceId) -> String {
    format!(
        "This repository was linked to {} before. Its reviews, also those of that space, will be \
        shared with the members of the new space.",
        space_name(space)
    )
}

pub fn space_line(space: SpaceId, line: &str) -> String {
    format!("{}: {line}", space_name(space))
}

pub fn space_code_unsure(error: &Error) -> String {
    format!("{SPACE_RECOVERY_USED} The code you just saved may not work: {error}")
}

pub fn space_removal_open(label: &str) -> String {
    format!("{label} was removed, but {SPACE_ATTENTION}")
}

pub fn space_outcome_lines(
    outcome: &AdminOutcome,
    name: impl Fn(DeviceId) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(error) = &outcome.access_refused {
        lines.push(format!(
            "The relay did not cut the access. A device that is signed in can only be \
            disconnected by its owner: {error}"
        ));
    }
    if let Some(error) = &outcome.access_pending {
        lines.push(format!("The relay has not confirmed yet that the access is cut: {error}"));
    }
    for cut in &outcome.dropped_cuts {
        let devices: Vec<String> = match cut {
            AccessCut::Device(device) => vec![name(*device)],
            AccessCut::Member(devices) => devices.iter().copied().map(&name).collect(),
        };
        lines.push(format!(
            "The relay never confirmed that the access of {} is cut, and it is not tried again",
            devices.join(", ")
        ));
    }
    if !outcome.held.is_empty() {
        lines.push(format!("Documents that could not be sent yet: {}", outcome.held.len()));
    }
    lines
}

pub fn space_unread_line(error: &str) -> String {
    format!("A programme could not be sent completely: {error}")
}

pub fn space_oversized_line(title: &str) -> String {
    format!(
        "The programme \"{title}\" is close to the size limit of a shared programme. Above the \
        limit its changes are no longer sent. Remove plans from it or split it"
    )
}

pub fn space_pull_lines(pulled: &PullOutcome) -> Vec<String> {
    let mut lines = Vec::new();
    if pulled.rewound {
        lines.push("The relay lost entries; they were sent again".to_owned());
    }
    if pulled.unsaved_entries > 0 {
        lines.push(super::plural(
            pulled.unsaved_entries,
            "entry was removed from the space without being in the copy that replaced it. \
            This device sends its content again",
            "entries were removed from the space without being in the copy that replaced them. \
            This device sends their content again",
        ));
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
    let signer = match change.signed_by_recovery {
        true => "the recovery code".to_owned(),
        false => change.signer.fingerprint(),
    };
    let recovery = if change.recovery_changed { ", the recovery code was changed" } else { "" };
    let removed: String =
        change.removed.iter().map(|device| format!(", removed \"{}\"", device.label)).collect();
    format!("Changed by {signer}{recovery}{removed}")
}
