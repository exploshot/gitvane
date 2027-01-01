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
use crate::copy;

const MILLIS_PER_MINUTE: i64 = 60 * 1000;
const MEMBER_PREFIX_CHARS: usize = 8;
const REMOVED_MEMBER_WORD: &str = "removed member";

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

fn line(text: impl std::fmt::Display) -> String {
    format!("{text}\n")
}

fn empty_listing(text: ::texts::Text) -> String {
    format!("{}\n{text}\n", copy::COMMON_SPACES)
}

fn loss_warning() -> &'static str {
    copy::SPACE_LOSS_WARNING.as_str()
}

fn fingerprint(device: &str) -> Result<String> {
    Ok(DeviceId::from_hex(device)?.fingerprint())
}

pub fn spaces(spaces: &[SpaceSummary]) -> String {
    if spaces.is_empty() {
        return empty_listing(copy::SPACE_NONE_LINE);
    }
    let rows = spaces
        .iter()
        .map(|space| {
            [
                space.space_id.clone(),
                role_word(space.role).to_owned(),
                space.linked_repositories.to_string(),
                if space.pending_change { copy::SPACE_PENDING } else { copy::COMMON_NO }.to_owned(),
            ]
        })
        .collect();
    let headers = [
        copy::SPACE_HEADER_SPACE.as_str(),
        copy::SPACE_HEADER_ROLE.as_str(),
        copy::SPACE_HEADER_REPOSITORIES.as_str(),
        copy::SPACE_HEADER_PENDING.as_str(),
    ];
    render_table(&copy::COMMON_SPACES, headers, rows)
}

pub fn account_spaces(spaces: &[RelaySpace]) -> String {
    if spaces.is_empty() {
        return empty_listing(copy::SPACE_ACCOUNT_NONE);
    }
    let rows = spaces
        .iter()
        .map(|space| [space.id.to_hex(), relay_role_word(space.role).to_owned()])
        .collect();
    let headers = [copy::SPACE_HEADER_SPACE.as_str(), copy::SPACE_HEADER_ROLE.as_str()];
    render_table(&copy::COMMON_SPACES, headers, rows)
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
    let headers = [
        copy::SPACE_HEADER_LABEL.as_str(),
        copy::SPACE_HEADER_ROLE.as_str(),
        copy::SPACE_HEADER_MEMBER.as_str(),
        copy::SPACE_HEADER_FINGERPRINT.as_str(),
        copy::SPACE_HEADER_DEVICE.as_str(),
    ];
    Ok(render_table(&copy::space_members_title(&status.space_id), headers, rows))
}

pub fn listing(listing: &MemberListing) -> Result<String> {
    let mut text = members(&listing.status)?;
    for (device, account) in &listing.accounts {
        text.push_str(&line(copy::space_relay_says_line(
            fingerprint(device)?,
            account.provider.escape_default(),
            account.subject.escape_default(),
        )));
    }
    for conflict in &listing.conflicts {
        text.push_str(&line(copy::space_conflict(
            sanitize(&conflict.scope),
            &conflict.name,
            &listing.status.space_id,
        )));
    }
    for device in &listing.removed_trusted {
        text.push_str(&line(copy::space_removed_trusted(
            sanitize(&device.label),
            &listing.status.space_id,
            &device.device_id,
        )));
    }
    Ok(text)
}

pub fn version_taken(taken: &TakenVersion) -> String {
    let mut text = line(copy::space_version_taken_line(&taken.document, taken.copy.display()));
    for device in &taken.refused {
        text.push_str(&line(copy::space_still_refused_line(device.fingerprint())));
    }
    if taken.dropped > 0 {
        text.push_str(&line(copy::space_dropped_entries(taken.dropped)));
    }
    text
}

pub fn trust_dropped(device: DeviceId) -> String {
    line(copy::space_trust_dropped(device.fingerprint()))
}

fn recovery_command(space: &str) -> String {
    format!("gv space recovery-code {space}")
}

pub fn code_saved(not_remembered: Option<&Error>) -> String {
    let saved = line(copy::SPACE_CODE_SAVED);
    match not_remembered {
        Some(error) => {
            let error = sanitize(&error.to_string());
            format!("{saved}{}", line(copy::space_vault_not_remembered(error)))
        }
        None => saved,
    }
}

pub fn code_not_saved(error: &Error) -> String {
    line(copy::space_code_not_saved(sanitize(&error.to_string())))
}

pub fn recovery_code_notice() -> String {
    format!("\n\n{}\n{}\n", loss_warning(), copy::SPACE_RECOVERY_NOTICE)
}

pub fn own_fingerprint(device: DeviceId) -> String {
    format!(
        "{}\n{}\n",
        copy::space_own_fingerprint(device.fingerprint()),
        copy::SPACE_OWN_FINGERPRINT_HINT
    )
}

pub fn delete_question(space: SpaceId, deletion: SpaceDeletion) -> String {
    let consequence = match deletion {
        SpaceDeletion::Everywhere => copy::SPACE_DELETE_EVERYWHERE,
        SpaceDeletion::Membership => copy::SPACE_DELETE_MEMBERSHIP,
        SpaceDeletion::LocalCopy => copy::COMMON_YOUR_ACCOUNT_HAS_NO_SUCH_SPACE,
    };
    format!(
        "{}\n{consequence}\n{}\n",
        copy::space_members_title(space.to_hex()),
        copy::SPACE_DELETE_FORGETS
    )
}

pub fn created(space: &SpaceStatus, recovery_code_set: bool) -> String {
    let created = line(copy::space_created(&space.space_id));
    if recovery_code_set {
        return created;
    }
    format!(
        "{created}{} {}\n{}\n",
        copy::SPACE_NO_RECOVERY_CODE,
        loss_warning(),
        copy::space_set_recovery_with(recovery_command(&space.space_id))
    )
}

pub fn created_without_code(space: &str) -> String {
    copy::space_created_without_code(space, recovery_command(space))
}

pub fn old_code_kept(space: &str) -> String {
    copy::space_old_code_kept(recovery_command(space))
}

pub fn admission_question(label: &str, device: DeviceId, seat: Seat) -> String {
    let consequence = match seat {
        Seat::Owner => copy::SPACE_JOINS_OWN.to_owned(),
        Seat::NewMember => copy::SPACE_JOINS_NEW.to_owned(),
        Seat::SameMemberAs(other) => copy::space_joins_same(other.fingerprint()),
    };
    format!(
        "{}\n{}\n{consequence}\n{}\n",
        copy::space_device_label(sanitize(label)),
        copy::space_fingerprint(device.fingerprint()),
        copy::SPACE_COMPARE_NEW_DEVICE
    )
}

pub fn join_question(status: &SpaceStatus, inviter: DeviceId) -> Result<String> {
    Ok(format!(
        "{}{}\n{}\n{}\n",
        members(status)?,
        copy::space_admitted_by(inviter.to_hex()),
        copy::space_fingerprint(inviter.fingerprint()),
        copy::SPACE_COMPARE_INVITER_LINE
    ))
}

pub fn recovery_question(status: &SpaceStatus) -> Result<String> {
    Ok(format!("{}{}\n", members(status)?, copy::SPACE_RECOVERY_OPENS))
}

pub fn removal_question(label: &str, device: DeviceId, member: bool) -> String {
    let consequence = if member {
        copy::COMMON_EVERY_DEVICE_OF_THIS_MEMBER_IS
    } else {
        copy::SPACE_REMOVES_DEVICE
    };
    format!(
        "{}\n{}\n{consequence}\n{}\n",
        copy::space_device_label(sanitize(label)),
        copy::space_fingerprint(device.fingerprint()),
        copy::SPACE_STAYS_READABLE
    )
}

pub fn removed(outcome: &AdminOutcome, member: bool, space: SpaceId) -> String {
    let mut text =
        line(if member { copy::SPACE_REMOVED_MEMBER_LINE } else { copy::SPACE_REMOVED_DEVICE });
    match (&outcome.access_pending, &outcome.access_refused) {
        (Some(error), _) => text.push_str(&pending_cut(&error.to_string(), space)),
        (None, Some(_)) if !member => text.push_str(&line(copy::SPACE_STILL_SIGNED_IN)),
        (None, Some(error)) => text.push_str(&refused_cut(&error.to_string())),
        (None, None) => {}
    }
    text.push_str(&dropped_cuts(&outcome.dropped_cuts));
    text.push_str(&held(&outcome.held));
    text
}

fn refused_cut(detail: &str) -> String {
    line(copy::space_refused_cut(sanitize(detail)))
}

fn dropped_cuts(cuts: &[AccessCut]) -> String {
    let given_up = |cut: &AccessCut| {
        let devices: Vec<String> = match cut {
            AccessCut::Device(device) => vec![device.fingerprint()],
            AccessCut::Member(devices) => devices.iter().map(DeviceId::fingerprint).collect(),
        };
        line(copy::space_dropped_cut(devices.join(", ")))
    };
    cuts.iter().map(given_up).collect()
}

fn pending_cut(detail: &str, space: SpaceId) -> String {
    format!(
        "{}\n{}\n",
        copy::space_pending_cut(sanitize(detail)),
        copy::space_pending_cut_finish(space.to_hex())
    )
}

fn held(documents: &[String]) -> String {
    if documents.is_empty() {
        return String::new();
    }
    line(copy::space_held(documents.len()))
}

pub fn clones_question(outcome: &LinkOutcome) -> String {
    let list = |title: ::texts::Text, paths: &[String]| {
        if paths.is_empty() {
            return String::new();
        }
        let paths: String = paths.iter().map(|path| format!("  {}\n", sanitize(path))).collect();
        format!("{title}\n{paths}")
    };
    format!(
        "{}{}{}\n",
        list(copy::SPACE_OTHER_CLONES, &outcome.same_root),
        list(copy::SPACE_UNCHECKED_REPOSITORIES, &outcome.unknown_root),
        copy::SPACE_CLONES_WARNING
    )
}

pub fn linked_elsewhere(space: &str) -> String {
    copy::space_linked_elsewhere(space)
}

pub fn linked(outcome: &LinkOutcome) -> String {
    let notes = if outcome.notes_elsewhere {
        line(copy::SPACE_NOTES_ELSEWHERE_LINE)
    } else {
        String::new()
    };
    format!("{}\n{notes}", copy::space_linked(outcome.documents))
}

pub fn unlinked(unlinked: bool, git_allowed: bool) -> String {
    let link = if unlinked { copy::SPACE_UNLINKED } else { copy::SPACE_NOT_LINKED };
    let git = if git_allowed { copy::SPACE_GIT_ALLOWED } else { copy::SPACE_GIT_NOT_ALLOWED };
    format!("{link}\n{git}\n")
}

pub fn synced(report: &SpaceReport, space: SpaceId) -> Result<String> {
    let SpaceReport { outcome, access_refused, access_pending, dropped_cuts: dropped, notices } =
        report;
    let pulled = &outcome.pulled;
    let mut text = line(copy::space_published_received(outcome.published, pulled.merged));
    text.push_str(&held(&outcome.held));
    for error in &outcome.unread {
        text.push_str(&line(copy::common_a_programme_could_not_be_sent(sanitize(error))));
    }
    for title in &outcome.oversized {
        text.push_str(&line(copy::space_programme_oversized(sanitize(title))));
    }
    if outcome.facts_wait {
        let minutes = PROGRAMME_FACTS_INTERVAL_MS / MILLIS_PER_MINUTE;
        text.push_str(&line(copy::space_facts_wait(minutes)));
    }
    if outcome.replaced > 0 {
        text.push_str(&line(copy::space_replaced(outcome.replaced)));
    }
    if pulled.unsaved_entries > 0 {
        text.push_str(&line(copy::space_unsaved(pulled.unsaved_entries)));
    }
    if pulled.rewound {
        text.push_str(&line(copy::COMMON_THE_RELAY_LOST_ENTRIES_THEY_WERE));
    }
    let overdue = pulled.overdue_records + pulled.overdue_gaps;
    if overdue > 0 {
        text.push_str(&line(copy::space_overdue(overdue)));
    }
    for device in &pulled.foreign_records {
        text.push_str(&line(copy::space_foreign_list(device.fingerprint())));
    }
    for (document, device) in &pulled.reused_operations {
        text.push_str(&line(copy::space_reused(device.fingerprint(), document, space.to_hex())));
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
        text.push_str(&line(copy::space_share_programmes_line(space.to_hex())));
    }
    if notices.replace_recovery_code {
        let command = recovery_command(&space.to_hex());
        text.push_str(&line(copy::space_replace_recovery(command)));
    }
    Ok(text)
}

fn change_text(change: &RecordChange) -> Result<String> {
    let signer = if change.signed_by_recovery {
        copy::SPACE_SIGNER_RECOVERY.to_owned()
    } else {
        change.signer.fingerprint()
    };
    let mut text = line(copy::space_list_changed_line(signer));
    if change.recovery_changed {
        text.push_str(&format!("  {}\n", copy::COMMON_THE_RECOVERY_CODE_WAS_CHANGED));
    }
    for device in &change.removed {
        let removed = copy::space_change_removed_line(
            sanitize(&device.label),
            fingerprint(&device.device_id)?,
        );
        text.push_str(&format!("  {removed}\n"));
    }
    Ok(text)
}

pub fn deleted(deletion: SpaceDeletion) -> String {
    line(match deletion {
        SpaceDeletion::Everywhere => copy::SPACE_DELETED_EVERYWHERE,
        SpaceDeletion::Membership => copy::SPACE_LEFT,
        SpaceDeletion::LocalCopy => copy::SPACE_DELETED_LOCAL,
    })
}
