use gitvane_core::space_service::{SpaceDeletion, SpaceSummary};
use providers::relay_spaces::{RelayRole, RelaySpace};
use shared_errors::{Error, Result};
use shared_types::{SpaceRole, SpaceStatus};
use team_docs::{DeviceId, PROGRAMME_FACTS_INTERVAL_MS, RecordChange, Seat, SpaceId};
use workspace_runtime::live_spaces::SpaceReport;
use workspace_runtime::space_admin::{AccessCut, AdminOutcome};
use workspace_runtime::space_link::LinkOutcome;
use workspace_runtime::space_replica::TakenVersion;

use super::{render_table, sanitize};
use crate::commands::space::MemberListing;

pub const DEVICE_CODE_PROMPT: &str = "Device code of the new device: ";
pub const ADMISSION_CODE_PROMPT: &str = "Admission code: ";
pub const RECOVERY_CODE_PROMPT: &str = "Recovery code: ";
pub const RECOVERY_CODE_TITLE: &str = "Recovery code, shown only once:\n\n";
pub const REPLACE_CODE: &str = "This device is admitted. The code you used must be replaced now.\n";
pub const SAVING_CODE: &str = "\nSaving the code to 1Password. Confirm there if it asks.\n";
pub const RECOVERY_CODE_SET: &str =
    "The new recovery code is active. Older codes no longer work.\n";
pub const REPLACE_QUESTION: &str = "This device already has this space. Joining again replaces \
    the device list it trusts now. Continue only if a member told you over another channel that \
    the space needs it.\n";
pub const TAKE_VERSION_QUESTION: &str = "Your copy of the document is replaced by the version \
    of the space, made of what was published to it first. Comments of yours that are not in the \
    space leave the review. Your copy is kept in a file first.\n";
const CODE_SAVED: &str = "1Password saved the recovery code.\n";
const TITLE: &str = "Spaces";
const MILLIS_PER_MINUTE: i64 = 60 * 1000;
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
const REMOVED_MEMBER_WORD: &str = "removed member";
const MEMBER_PREFIX_CHARS: usize = 8;
const LOSS_WARNING: &str = "Without this code the space is lost when all your devices are lost. \
    The code does not replace your GitVane account: without the account the relay refuses the space.";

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

pub fn account_spaces(spaces: &[RelaySpace]) -> String {
    if spaces.is_empty() {
        return NO_ACCOUNT_SPACES.to_owned();
    }
    let rows = spaces
        .iter()
        .map(|space| [space.id.to_hex(), relay_role_word(space.role).to_owned()])
        .collect();
    render_table(TITLE, ACCOUNT_HEADERS, rows)
}

pub fn members(status: &SpaceStatus) -> Result<String> {
    let held = status.devices.iter().map(|device| (device, role_word(device.role)));
    let gone = status.removed_members.iter().map(|device| (device, REMOVED_MEMBER_WORD));
    let rows = held
        .chain(gone)
        .map(|(device, role)| {
            Ok([
                sanitize(&device.label),
                role.to_owned(),
                device.member_id.chars().take(MEMBER_PREFIX_CHARS).collect(),
                fingerprint(&device.device_id)?,
                device.device_id.clone(),
            ])
        })
        .collect::<Result<_>>()?;
    Ok(render_table(&format!("Space {}", status.space_id), MEMBER_HEADERS, rows))
}

pub fn listing(listing: &MemberListing) -> Result<String> {
    let mut text = members(&listing.status)?;
    for (device, account) in &listing.accounts {
        text.push_str(&format!(
            "Relay says: {} is {} account {}\n",
            fingerprint(device)?,
            account.provider.escape_default(),
            account.subject.escape_default()
        ));
    }
    for conflict in &listing.conflicts {
        text.push_str(&format!(
            "Conflicting versions of {} ({}); gv space take-version {} {}\n",
            sanitize(&conflict.scope),
            conflict.name,
            listing.status.space_id,
            conflict.name
        ));
    }
    for device in &listing.removed_trusted {
        text.push_str(&format!(
            "\"{}\" was removed but is still trusted by hand; gv space drop-trust {} {}\n",
            sanitize(&device.label),
            listing.status.space_id,
            device.device_id
        ));
    }
    Ok(text)
}

pub fn version_taken(taken: &TakenVersion) -> String {
    let mut text = format!(
        "Took the space's version of {}. Your copy is in {}\n",
        taken.document,
        taken.copy.display()
    );
    for device in &taken.refused {
        text.push_str(&format!(
            "Still refused: conflicting edits of device {}\n",
            device.fingerprint()
        ));
    }
    if taken.dropped > 0 {
        text.push_str(&format!("{} earlier entries are not part of this version\n", taken.dropped));
    }
    text
}

pub fn trust_dropped(device: DeviceId) -> String {
    format!("Dropped the manual trust in {}\n", device.fingerprint())
}

fn recovery_command(space: &str) -> String {
    format!("gv space recovery-code {space}")
}

pub fn code_saved(not_remembered: Option<&Error>) -> String {
    match not_remembered {
        Some(error) => {
            format!("{CODE_SAVED}The vault was not remembered: {}\n", sanitize(&error.to_string()))
        }
        None => CODE_SAVED.to_owned(),
    }
}

pub fn code_not_saved(error: &Error) -> String {
    format!("The code was not saved to 1Password: {}\n", sanitize(&error.to_string()))
}

pub fn recovery_code_notice() -> String {
    format!(
        "\n\n{LOSS_WARNING}\n\
        Confirm after you stored the code in a safe place; it replaces any earlier code.\n"
    )
}

pub fn own_fingerprint(device: DeviceId) -> String {
    format!(
        "Fingerprint of this device: {}\nThe other side must see the same one; tell it over \
        another channel, never together with the code.\n",
        device.fingerprint()
    )
}

pub fn delete_question(space: SpaceId, deletion: SpaceDeletion) -> String {
    let consequence = match deletion {
        SpaceDeletion::Everywhere => "You own it: it is deleted at the relay for every member.",
        SpaceDeletion::Membership => {
            "You do not own it: your account leaves the space and none of your devices can sync it \
            any more. The other members keep it."
        }
        SpaceDeletion::LocalCopy => {
            "Your account has no such space at the relay: only the copy on this device is deleted."
        }
    };
    format!(
        "Space {}\n{consequence}\nThis device forgets its copy and its repository links. Reviews \
        stay on this device.\n",
        space.to_hex()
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

pub fn removed(outcome: &AdminOutcome, member: bool, space: SpaceId) -> String {
    let mut text = if member { "Removed the member" } else { "Removed the device" }.to_owned();
    text.push_str(" from the space\n");
    match (&outcome.access_pending, &outcome.access_refused) {
        (Some(error), _) => text.push_str(&pending_cut(&error.to_string(), space)),
        (None, Some(_)) if !member => {
            text.push_str(
                "The device is still signed in at the relay; only its owner can end that.\n",
            );
        }
        (None, Some(error)) => text.push_str(&refused_cut(&error.to_string())),
        (None, None) => {}
    }
    text.push_str(&dropped_cuts(&outcome.dropped_cuts));
    text.push_str(&held(&outcome.held));
    text
}

fn refused_cut(detail: &str) -> String {
    format!("The relay refused to cut an access: {}\n", sanitize(detail))
}

fn dropped_cuts(cuts: &[AccessCut]) -> String {
    let given_up = |cut: &AccessCut| {
        let devices: Vec<String> = match cut {
            AccessCut::Device(device) => vec![device.fingerprint()],
            AccessCut::Member(devices) => devices.iter().map(DeviceId::fingerprint).collect(),
        };
        format!(
            "The relay never confirmed that the access of {} is cut, and it is NOT tried again\n",
            devices.join(", ")
        )
    };
    cuts.iter().map(given_up).collect()
}

fn pending_cut(detail: &str, space: SpaceId) -> String {
    format!(
        "The relay has NOT confirmed that the access is cut: {}\nFinish it with gv space sync {}\n",
        sanitize(detail),
        space.to_hex()
    )
}

fn held(documents: &[String]) -> String {
    if documents.is_empty() {
        return String::new();
    }
    format!("{} documents could not be published yet\n", documents.len())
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

pub fn linked(outcome: &LinkOutcome) -> String {
    let documents = outcome.documents;
    let notes = if outcome.notes_elsewhere {
        "Notes on code are not shared from here: another clone with the same history owns them\n"
    } else {
        ""
    };
    format!(
        "Linked the repository; {documents} existing reviews and its programmes will be shared\n\
         {notes}"
    )
}

pub fn unlinked(unlinked: bool, git_allowed: bool) -> String {
    let link = if unlinked { UNLINKED } else { NOT_LINKED };
    let git = if git_allowed { GIT_ALLOWED } else { GIT_NOT_ALLOWED };
    format!("{link}{git}")
}

pub fn synced(report: &SpaceReport, space: SpaceId) -> Result<String> {
    let SpaceReport { outcome, access_refused, access_pending, dropped_cuts: dropped, notices } =
        report;
    let pulled = &outcome.pulled;
    let mut text = format!("Published {}, received {}\n", outcome.published, pulled.merged);
    text.push_str(&held(&outcome.held));
    for error in &outcome.unread {
        text.push_str(&format!("A programme could not be sent completely: {}\n", sanitize(error)));
    }
    for title in &outcome.oversized {
        text.push_str(&format!(
            "The programme \"{}\" is close to the size limit of a shared programme. Above the \
            limit its changes are no longer sent. Remove plans from it or split it\n",
            sanitize(title)
        ));
    }
    if outcome.facts_wait {
        text.push_str(&format!(
            "New pull request states of your programmes are not sent yet; they go out at most \
            every {} minutes\n",
            PROGRAMME_FACTS_INTERVAL_MS / MILLIS_PER_MINUTE
        ));
    }
    if outcome.replaced > 0 {
        text.push_str(&format!("Replaced {} entries by newer full copies\n", outcome.replaced));
    }
    if pulled.unsaved_entries > 0 {
        text.push_str(&format!(
            "{} entries were removed from the space without being in the copy that replaced them; \
            this device sends their content again\n",
            pulled.unsaved_entries
        ));
    }
    if pulled.rewound {
        text.push_str("The relay lost entries; they were sent again\n");
    }
    let overdue = pulled.overdue_records + pulled.overdue_gaps;
    if overdue > 0 {
        text.push_str(&format!("{overdue} entries miss data for a long time\n"));
    }
    for device in &pulled.foreign_records {
        text.push_str(&format!("Refused a device list signed by {}\n", device.fingerprint()));
    }
    for (document, device) in &pulled.reused_operations {
        text.push_str(&format!(
            "Refused conflicting edits of device {} in {document}; gv space take-version {} \
            {document} takes the space's version\n",
            device.fingerprint(),
            space.to_hex()
        ));
    }
    if let Some(error) = access_refused {
        text.push_str(&refused_cut(&error.to_string()));
    }
    if let Some(error) = access_pending {
        text.push_str(&pending_cut(&error.to_string(), space));
    }
    text.push_str(&dropped_cuts(dropped));
    for change in &notices.changes {
        text.push_str(&change_text(change)?);
    }
    if notices.share_programmes {
        text.push_str(&format!(
            "Programmes of a linked repository are not shared yet. To share them run gv space \
            link {} in that repository; it lists what is shared\n",
            space.to_hex()
        ));
    }
    if notices.replace_recovery_code {
        let command = recovery_command(&space.to_hex());
        text.push_str(&format!("The recovery code was used and must be replaced: {command}\n"));
    }
    Ok(text)
}

fn change_text(change: &RecordChange) -> Result<String> {
    let signer = if change.signed_by_recovery {
        "the RECOVERY CODE".to_owned()
    } else {
        change.signer.fingerprint()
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
        SpaceDeletion::Membership => "Left the space\n",
        SpaceDeletion::LocalCopy => "Deleted this device's copy of the space\n",
    }
}
