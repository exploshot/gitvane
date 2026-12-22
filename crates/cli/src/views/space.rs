use gitvane_core::space_service::{AccountSpace, SpaceDeletion, SpaceSummary};
use providers::relay_spaces::RelayRole;
use serde::Serialize;
use shared_errors::{Error, Result};
use shared_types::{SpaceDevice, SpaceRole, SpaceStatus};
use team_docs::{DeviceId, Seat};
use workspace_runtime::space_link::LinkOutcome;

use super::{render_table, sanitize};

pub const DEVICE_CODE_PROMPT: &str = "Device code of the new device: ";
pub const ADMISSION_CODE_PROMPT: &str = "Admission code: ";
pub const RECOVERY_CODE_PROMPT: &str = "Recovery code: ";
pub const RECOVERY_CODE_SET: &str =
    "The new recovery code is active. Older codes no longer work.\n";
pub const REPLACE_QUESTION: &str = "This device already has this space. Joining again replaces \
    the device list it trusts now. Continue only if a member told you over another channel that \
    the space needs it.\n";
pub const LINK_CONSEQUENCE: &str = "All branch reviews and local pull request reviews of this \
    repository will be shared with every member of the space.\n";
pub const DELETE_QUESTION: &str = "If your account owns the space, it is deleted at the relay for \
    every member. This device forgets its copy and its repository links. Reviews stay on this \
    device.\n";
const TITLE: &str = "Spaces";
const NO_SPACES: &str = "Spaces\nThis device has no space.\n";
const NO_ACCOUNT_SPACES: &str = "Spaces\nThe account has no space.\n";
const HEADERS: [&str; 4] = ["SPACE", "ROLE", "REPOSITORIES", "PENDING"];
const ACCOUNT_HEADERS: [&str; 2] = ["SPACE", "ROLE"];
const MEMBER_HEADERS: [&str; 5] = ["LABEL", "ROLE", "MEMBER", "FINGERPRINT", "DEVICE"];
const UNLINKED: &str = "Unlinked the repository\n";
const NOT_LINKED: &str = "The repository is not linked to a space\n";
const GIT_ALLOWED: &str = "Its reviews can be published through Git again\n";
const GIT_NOT_ALLOWED: &str =
    "Reviews that were shared stay out of Git until you run gv space unlink --allow-git\n";
const PENDING: &str = "yes, run gv space sync";
const NOT_PENDING: &str = "no";
const MEMBER_PREFIX_CHARS: usize = 8;
const LOSS_WARNING: &str = "Without this code the space is lost when all your devices are lost. \
    The code does not replace your GitVane account: without the account the relay refuses the space.";

#[derive(Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "detail")]
pub enum RelayAccess {
    Cut,
    Refused(String),
    Pending(String),
}

impl RelayAccess {
    pub fn new(refused: Option<&Error>, pending: Option<&Error>) -> Self {
        match (pending, refused) {
            (Some(error), _) => Self::Pending(error.to_string()),
            (None, Some(error)) => Self::Refused(error.to_string()),
            (None, None) => Self::Cut,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalReply {
    pub device: String,
    pub member: bool,
    pub access: RelayAccess,
    pub held: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListChange {
    pub record: String,
    pub signer: String,
    pub signed_by_recovery: bool,
    pub recovery_changed: bool,
    pub removed: Vec<SpaceDevice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReply {
    pub published: usize,
    pub merged: usize,
    pub held: Vec<String>,
    pub rewound: bool,
    pub overdue: usize,
    pub foreign_records: Vec<String>,
    pub reused_operations: Vec<String>,
    pub access_refused: Option<String>,
    pub access_pending: Option<String>,
    pub replace_recovery_code: bool,
    pub changes: Vec<ListChange>,
}

fn role_word(role: SpaceRole) -> &'static str {
    match role {
        SpaceRole::Admin => "admin",
        SpaceRole::Writer => "writer",
        SpaceRole::Recovery => "recovery code",
    }
}

fn relay_role_word(role: RelayRole) -> &'static str {
    match role {
        RelayRole::Owner => "owner",
        RelayRole::Writer => "writer",
        RelayRole::Reader => "reader",
    }
}

fn fingerprint(device: &str) -> Result<String> {
    Ok(DeviceId::from_hex(device)?.fingerprint())
}

pub fn spaces(spaces: &[SpaceSummary]) -> String {
    if spaces.is_empty() {
        return NO_SPACES.to_owned();
    }
    let rows = spaces
        .iter()
        .map(|space| {
            [
                space.space_id.clone(),
                role_word(space.role).to_owned(),
                space.linked_repositories.to_string(),
                if space.pending_change { PENDING } else { NOT_PENDING }.to_owned(),
            ]
        })
        .collect();
    render_table(TITLE, HEADERS, rows)
}

pub fn account_spaces(spaces: &[AccountSpace]) -> String {
    if spaces.is_empty() {
        return NO_ACCOUNT_SPACES.to_owned();
    }
    let rows = spaces
        .iter()
        .map(|space| [space.space_id.clone(), relay_role_word(space.role).to_owned()])
        .collect();
    render_table(TITLE, ACCOUNT_HEADERS, rows)
}

pub fn members(status: &SpaceStatus) -> Result<String> {
    let rows = status
        .devices
        .iter()
        .map(|device| {
            Ok([
                sanitize(&device.label),
                role_word(device.role).to_owned(),
                device.member_id.chars().take(MEMBER_PREFIX_CHARS).collect(),
                fingerprint(&device.device_id)?,
                device.device_id.clone(),
            ])
        })
        .collect::<Result<_>>()?;
    Ok(render_table(&format!("Space {}", status.space_id), MEMBER_HEADERS, rows))
}

fn recovery_command(space: &str) -> String {
    format!("gv space recovery-code {space}")
}

pub fn recovery_code(code: &str) -> String {
    format!(
        "Recovery code, shown only once:\n\n{code}\n\n{LOSS_WARNING}\n\
        Confirm after you stored the code in a safe place; it replaces any earlier code.\n"
    )
}

pub fn replacement_code(code: &str) -> String {
    format!(
        "This device is admitted. The code you used must be replaced now.\n{}",
        recovery_code(code)
    )
}

pub fn created(space: &SpaceStatus, recovery_code_set: bool) -> String {
    let created = format!("Created space {}\n", space.space_id);
    if recovery_code_set {
        return created;
    }
    format!(
        "{created}The space has no recovery code. {LOSS_WARNING}\nSet one with {}\n",
        recovery_command(&space.space_id)
    )
}

pub fn created_without_code(space: &str) -> String {
    format!(
        "space {space} was created but has no confirmed recovery code; set one with {}",
        recovery_command(space)
    )
}

pub fn old_code_kept(space: &str) -> String {
    format!(
        "this device is admitted, but the new recovery code may not be active and the used one \
        may still work; replace it with {}",
        recovery_command(space)
    )
}

pub fn admission_question(label: &str, device: DeviceId, seat: Seat) -> String {
    let consequence = match seat {
        Seat::Owner => "It joins as your own device and may admit and remove devices.".to_owned(),
        Seat::NewMember => "It joins as a new member and can read the whole history.".to_owned(),
        Seat::SameMemberAs(other) => format!(
            "It joins as another device of the member with device {} and can read the whole history.",
            other.fingerprint()
        ),
    };
    format!(
        "Device \"{}\"\nFingerprint {}\n{consequence}\nCompare the fingerprint with the new \
        device over another channel.\n",
        sanitize(label),
        device.fingerprint()
    )
}

pub fn join_question(status: &SpaceStatus, inviter: DeviceId) -> Result<String> {
    Ok(format!(
        "{}Admitted by {}\nFingerprint {}\nCompare the fingerprint with the inviting member over \
        another channel. Nothing is stored until you confirm.\n",
        members(status)?,
        inviter.to_hex(),
        inviter.fingerprint()
    ))
}

pub fn recovery_question(status: &SpaceStatus) -> Result<String> {
    Ok(format!(
        "{}The recovery code opens this space. This device joins as an admin and the members see \
        that the code was used.\n",
        members(status)?
    ))
}

pub fn removal_question(label: &str, device: DeviceId, member: bool) -> String {
    let consequence = if member {
        "Every device of this member is removed and their account loses access at the relay."
    } else {
        "Only this device is removed. While its owner stays a member, it keeps its relay access \
        and can still fetch encrypted data, but not read anything new."
    };
    format!(
        "Device \"{}\"\nFingerprint {}\n{consequence}\nWhat was already shared stays readable for it.\n",
        sanitize(label),
        device.fingerprint()
    )
}

pub fn removed(reply: &RemovalReply, space: &str) -> String {
    let mut text =
        if reply.member { "Removed the member" } else { "Removed the device" }.to_owned();
    text.push_str(" from the space\n");
    match &reply.access {
        RelayAccess::Cut => {}
        RelayAccess::Refused(_) if !reply.member => {
            text.push_str(
                "The device is still signed in at the relay; only its owner can end that.\n",
            );
        }
        RelayAccess::Refused(detail) => {
            text.push_str(&format!("The relay refused to cut the access: {}\n", sanitize(detail)));
        }
        RelayAccess::Pending(detail) => text.push_str(&pending_cut(detail, space)),
    }
    text.push_str(&held(&reply.held));
    text
}

fn pending_cut(detail: &str, space: &str) -> String {
    format!(
        "The relay has NOT confirmed that the access is cut: {}\nFinish it with gv space sync {space}\n",
        sanitize(detail)
    )
}

fn held(documents: &[String]) -> String {
    if documents.is_empty() {
        return String::new();
    }
    format!("{} reviews wait for missing data and were not published\n", documents.len())
}

pub fn clones_question(outcome: &LinkOutcome) -> String {
    let list = |title: &str, paths: &[String]| {
        if paths.is_empty() {
            return String::new();
        }
        let paths: String = paths.iter().map(|path| format!("  {}\n", sanitize(path))).collect();
        format!("{title}\n{paths}")
    };
    format!(
        "{}{}Reviews of clones with the same history have the same names. Continue only if none \
        of these must stay out of the space.\n",
        list("Other clones of this repository:", &outcome.same_root),
        list("Repositories that could not be checked:", &outcome.unknown_root)
    )
}

pub fn linked_elsewhere(space: &str) -> String {
    format!(
        "the other space is {space}; run gv space unlink while the link is active, then link with \
        --moves-from {space}"
    )
}

pub fn linked(documents: usize) -> String {
    format!("Linked the repository; {documents} existing reviews will be shared\n")
}

pub fn unlinked(unlinked: bool, git_allowed: bool) -> String {
    let link = if unlinked { UNLINKED } else { NOT_LINKED };
    let git = if git_allowed { GIT_ALLOWED } else { GIT_NOT_ALLOWED };
    format!("{link}{git}")
}

pub fn synced(reply: &SyncReply, space: &str) -> Result<String> {
    let mut text = format!("Published {}, received {}\n", reply.published, reply.merged);
    text.push_str(&held(&reply.held));
    if reply.rewound {
        text.push_str("The relay lost entries; they were sent again\n");
    }
    if reply.overdue > 0 {
        text.push_str(&format!("{} entries miss data for a long time\n", reply.overdue));
    }
    for device in &reply.foreign_records {
        text.push_str(&format!("Refused a device list signed by {}\n", fingerprint(device)?));
    }
    for device in &reply.reused_operations {
        text.push_str(&format!("Refused conflicting edits of device {}\n", fingerprint(device)?));
    }
    if let Some(detail) = &reply.access_refused {
        text.push_str(&format!("The relay refused to cut an access: {}\n", sanitize(detail)));
    }
    if let Some(detail) = &reply.access_pending {
        text.push_str(&pending_cut(detail, space));
    }
    for change in &reply.changes {
        text.push_str(&change_text(change)?);
    }
    if reply.replace_recovery_code {
        let command = recovery_command(space);
        text.push_str(&format!("The recovery code was used and must be replaced: {command}\n"));
    }
    Ok(text)
}

fn change_text(change: &ListChange) -> Result<String> {
    let signer = if change.signed_by_recovery {
        "the RECOVERY CODE".to_owned()
    } else {
        fingerprint(&change.signer)?
    };
    let mut text = format!("The device list was changed by {signer}\n");
    if change.recovery_changed {
        text.push_str("  the recovery code was changed\n");
    }
    for device in &change.removed {
        text.push_str(&format!(
            "  removed \"{}\" {}\n",
            sanitize(&device.label),
            fingerprint(&device.device_id)?
        ));
    }
    Ok(text)
}

pub fn deleted(deletion: SpaceDeletion) -> &'static str {
    match deletion {
        SpaceDeletion::Everywhere => "Deleted the space for all members\n",
        SpaceDeletion::LocalCopy => "Deleted this device's copy of the space\n",
    }
}
