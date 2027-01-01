use super::{
    SPACE_ADD_DEVICE, SPACE_ALLOW_GIT, SPACE_ATTENTION, SPACE_CREATE, SPACE_DROP_TRUST, SPACE_JOIN,
    SPACE_LINK, SPACE_NEW_RECOVERY, SPACE_RECOVERY_USED, SPACE_REMOVE_DEVICE, SPACE_REMOVE_MEMBER,
    SPACE_TAKE_VERSION, SPACE_UNLINK, SPACE_USE_RECOVERY,
};

use crate::symbols::DETAIL_SEPARATOR;
use gitvane_core::space_service::{
    GIT_PUBLISHING_CONSEQUENCE, LINK_CONSEQUENCE, SpaceAccountName, SpaceDeletion,
};
use shared_errors::Error;
use shared_types::SpaceRole;
use team_docs::{DeviceId, RecordChange, SpaceId};
use workspace_runtime::space_admin::{AccessCut, AdminOutcome, Removal};
use workspace_runtime::space_replica::{PullOutcome, TakenVersion};

use super::COMMON_CANCEL;
use crate::model::{SpaceState, SpaceStep};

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

fn label_field() -> (&'static str, &'static str) {
    (super::SPACE_DEVICE_NAME_LABEL.as_str(), super::SPACE_DEVICE_NAME_PLACEHOLDER.as_str())
}

fn step(title: &'static str, submit: &'static str) -> SpaceStepText {
    SpaceStepText {
        title,
        text: String::new(),
        cancel: COMMON_CANCEL.as_str(),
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
        SpaceStep::Create => step(SPACE_CREATE.as_str(), SPACE_CREATE.as_str())
            .text(super::SPACE_CREATE_TEXT.as_str())
            .field(label_field()),
        SpaceStep::JoinName => step(SPACE_JOIN.as_str(), super::SPACE_CONTINUE.as_str())
            .text(super::SPACE_JOIN_NAME_TEXT.as_str())
            .field(label_field()),
        SpaceStep::JoinCode { .. } => step(SPACE_JOIN.as_str(), super::SPACE_CONTINUE.as_str())
            .text(super::SPACE_JOIN_CODE_TEXT.as_str())
            .shown(super::SPACE_OWN_DEVICE_CODE.as_str())
            .field((
                super::SPACE_ADMISSION_CODE_FIELD.as_str(),
                super::SPACE_CODE_PLACEHOLDER.as_str(),
            )),
        SpaceStep::JoinConfirm { replaces_stored, .. } => {
            step(SPACE_JOIN.as_str(), SPACE_JOIN.as_str())
                .text(match *replaces_stored {
                    true => format!(
                        "{} {}",
                        super::SPACE_REPLACES_STORED.as_str(),
                        super::SPACE_COMPARE_INVITER.as_str()
                    ),
                    false => super::SPACE_COMPARE_INVITER.as_str().to_owned(),
                })
                .shown(super::SPACE_INVITING_FINGERPRINT.as_str())
                .confirm(super::SPACE_COMPARED.as_str())
        }
        SpaceStep::AddDevice { .. } => {
            step(SPACE_ADD_DEVICE.as_str(), super::SPACE_CONTINUE.as_str())
                .text(super::SPACE_ADD_DEVICE_TEXT.as_str())
                .field((
                    super::SPACE_NEW_DEVICE_CODE.as_str(),
                    super::SPACE_CODE_PLACEHOLDER.as_str(),
                ))
        }
        SpaceStep::Admit { .. } => {
            step(SPACE_ADD_DEVICE.as_str(), super::SPACE_CREATE_ADMISSION_CODE.as_str())
                .text(super::SPACE_ADMIT_TEXT.as_str())
                .shown(super::SPACE_NEW_DEVICE_FINGERPRINT.as_str())
                .confirm(super::SPACE_COMPARED.as_str())
        }
        SpaceStep::Admitted { .. } => step(SPACE_ADD_DEVICE.as_str(), super::COMMON_DONE.as_str())
            .text(super::SPACE_ADMITTED_TEXT.as_str())
            .shown(super::SPACE_ADMISSION_CODE_ONCE.as_str()),
        SpaceStep::RecoveryCode { forced, .. } => SpaceStepText {
            cancel: super::SPACE_NO_NEW_CODE.as_str(),
            ..step(SPACE_NEW_RECOVERY.as_str(), super::COMMON_DONE.as_str())
        }
        .text(match *forced {
            true => format!(
                "{} {}",
                super::SPACE_CODE_WAS_USED.as_str(),
                super::SPACE_RECOVERY_CODE_EXPLAINED.as_str()
            ),
            false => super::SPACE_RECOVERY_CODE_EXPLAINED.as_str().to_owned(),
        })
        .shown(super::SPACE_RECOVERY_CODE_ONCE.as_str())
        .confirm(super::SPACE_RECOVERY_CODE_SAVED.as_str()),
        SpaceStep::RecoverCode { .. } => {
            step(SPACE_USE_RECOVERY.as_str(), super::SPACE_CONTINUE.as_str())
                .text(super::SPACE_RECOVER_CODE_TEXT.as_str())
                .field((
                    super::SPACE_ROLE_RECOVERY.as_str(),
                    super::SPACE_CODE_PLACEHOLDER.as_str(),
                ))
        }
        SpaceStep::RecoverName => step(SPACE_USE_RECOVERY.as_str(), super::SPACE_CONTINUE.as_str())
            .text(super::SPACE_RECOVER_NAME_TEXT.as_str())
            .field(label_field()),
        SpaceStep::Remove { removal, label, own, .. } => {
            let (title, consequence) = match (removal, own) {
                (Removal::MemberOf(_), _) => (
                    SPACE_REMOVE_MEMBER.as_str(),
                    super::COMMON_EVERY_DEVICE_OF_THIS_MEMBER_IS.as_str(),
                ),
                (Removal::Device(_), true) => {
                    (SPACE_REMOVE_DEVICE.as_str(), super::SPACE_REMOVES_OWN_DEVICE.as_str())
                }
                (Removal::Device(_), false) => {
                    (SPACE_REMOVE_DEVICE.as_str(), super::SPACE_REMOVES_FOREIGN_DEVICE.as_str())
                }
            };
            step(title, title).text(super::space_remove_text(label, consequence))
        }
        SpaceStep::Delete { space, deletion } => {
            let (title, consequence) = match deletion {
                SpaceDeletion::Everywhere => {
                    (super::SPACE_DELETE_TITLE.as_str(), super::SPACE_DELETES_EVERYWHERE.as_str())
                }
                SpaceDeletion::Membership => {
                    (super::SPACE_LEAVE_TITLE.as_str(), super::SPACE_LEAVES.as_str())
                }
                SpaceDeletion::LocalCopy => (
                    super::SPACE_DELETE_COPY_TITLE.as_str(),
                    super::COMMON_YOUR_ACCOUNT_HAS_NO_SUCH_SPACE.as_str(),
                ),
            };
            step(title, title)
                .text(super::space_delete_text(consequence))
                .field((super::space_type_to_confirm(space_short_id(*space)).as_str(), ""))
        }
        SpaceStep::TakeVersion { scope, .. } => {
            step(SPACE_TAKE_VERSION.as_str(), SPACE_TAKE_VERSION.as_str())
                .text(super::space_take_version_text(scope))
        }
        SpaceStep::DropTrust { label, .. } => {
            step(SPACE_DROP_TRUST.as_str(), SPACE_DROP_TRUST.as_str())
                .text(super::space_drop_trust_text(label))
        }
        SpaceStep::Link { moves_from, clones, .. } => {
            let link = step(SPACE_LINK.as_str(), SPACE_LINK.as_str()).text(LINK_CONSEQUENCE);
            if moves_from.is_some() || !clones.is_empty() {
                link.confirm(super::SPACE_LINK_CONFIRM.as_str())
            } else {
                link
            }
        }
        SpaceStep::Unlink { allow_git: true, .. } => {
            step(SPACE_ALLOW_GIT.as_str(), SPACE_ALLOW_GIT.as_str())
                .text(GIT_PUBLISHING_CONSEQUENCE)
        }
        SpaceStep::Unlink { .. } => step(SPACE_UNLINK.as_str(), SPACE_UNLINK.as_str())
            .text(super::SPACE_UNLINK_TEXT.as_str()),
    }
}

pub fn space_short_id(space: SpaceId) -> String {
    space.to_hex().chars().take(SHORT_ID_CHARS).collect()
}

pub fn space_name(space: SpaceId) -> String {
    super::space_unnamed(space_short_id(space))
}

pub fn space_fingerprint(device: DeviceId) -> String {
    let fingerprint: Vec<char> = device.fingerprint().chars().collect();
    let groups: Vec<String> =
        fingerprint.chunks(FINGERPRINT_GROUP).map(|group| group.iter().collect()).collect();
    groups.join(" ")
}

pub fn space_account_name(account: &SpaceAccountName) -> String {
    super::space_relay_says(&account.provider, &account.subject)
}

pub fn space_device_line(device: DeviceId, account: Option<String>) -> String {
    let fingerprint = space_fingerprint(device);
    match account {
        Some(account) => format!("{fingerprint}{DETAIL_SEPARATOR}{account}"),
        None => fingerprint,
    }
}

pub fn space_version_taken(taken: &TakenVersion) -> String {
    let mut lines = vec![super::space_earlier_copy(taken.copy.display())];
    lines.extend(
        taken.refused.iter().map(|device| super::space_still_refused(device.fingerprint())),
    );
    if taken.dropped > 0 {
        lines.push(super::space_earlier_entries(taken.dropped));
    }
    lines.join("\n")
}

pub fn space_device(label: &str, device: DeviceId) -> String {
    format!("\"{label}\" ({})", device.fingerprint())
}

pub fn space_seat_same_member(label: &str, device: DeviceId) -> String {
    super::space_same_member_device(space_device(label, device))
}

pub fn space_state_label(state: SpaceState) -> &'static str {
    match state {
        SpaceState::Waiting => super::COMMON_WAITING.as_str(),
        SpaceState::Synced => super::SPACE_STATE_SYNCED.as_str(),
        SpaceState::Busy => super::SPACE_STATE_BUSY.as_str(),
        SpaceState::Failed => super::SPACE_STATE_FAILED.as_str(),
    }
}

pub fn space_role_label(role: SpaceRole) -> &'static str {
    match role {
        SpaceRole::Admin => "Admin",
        SpaceRole::Writer => super::COMMON_MEMBER.as_str(),
        SpaceRole::Recovery => super::SPACE_ROLE_RECOVERY.as_str(),
    }
}

pub fn space_summary(devices: usize, repositories: usize, recovery_code: bool) -> String {
    let recovery = if recovery_code {
        super::SPACE_RECOVERY_CODE_SET.as_str()
    } else {
        super::SPACE_RECOVERY_CODE_NONE.as_str()
    };
    [
        super::space_summary_devices(devices),
        super::space_summary_repositories(repositories),
        recovery.to_owned(),
    ]
    .join(DETAIL_SEPARATOR)
}

pub fn space_moves_from(space: SpaceId) -> String {
    super::space_moves_from_text(space_name(space))
}

pub fn space_line(space: SpaceId, line: ::texts::Text) -> ::texts::Label {
    ::texts::Label::sentence(move || format!("{}: {line}", space_name(space)))
}

pub fn space_code_unsure(error: &Error) -> String {
    format!("{SPACE_RECOVERY_USED} {}", super::space_code_unsure_text(error))
}

pub fn space_removal_open(label: String) -> ::texts::Label {
    ::texts::Label::sentence(move || super::space_removal_open_text(&label, SPACE_ATTENTION))
}

pub fn space_outcome_lines(
    outcome: &AdminOutcome,
    name: impl Fn(DeviceId) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(error) = &outcome.access_refused {
        lines.push(super::space_access_refused(error));
    }
    if let Some(error) = &outcome.access_pending {
        lines.push(super::space_access_pending(error));
    }
    for cut in &outcome.dropped_cuts {
        let devices: Vec<String> = match cut {
            AccessCut::Device(device) => vec![name(*device)],
            AccessCut::Member(devices) => devices.iter().copied().map(&name).collect(),
        };
        lines.push(super::space_cut_dropped(devices.join(", ")));
    }
    if !outcome.held.is_empty() {
        lines.push(super::space_documents_held(outcome.held.len()));
    }
    lines
}

pub fn space_pull_lines(pulled: &PullOutcome) -> Vec<String> {
    let mut lines = Vec::new();
    if pulled.rewound {
        lines.push(super::COMMON_THE_RELAY_LOST_ENTRIES_THEY_WERE.as_str().to_owned());
    }
    if pulled.unsaved_entries > 0 {
        lines.push(super::space_unsaved_entries(pulled.unsaved_entries));
    }
    let overdue = pulled.overdue_records + pulled.overdue_gaps;
    if overdue > 0 {
        lines.push(super::space_overdue_entries(overdue));
    }
    for device in &pulled.foreign_records {
        lines.push(super::space_refused_device_list(device.fingerprint()));
    }
    for (_, device) in &pulled.reused_operations {
        lines.push(super::space_refused_edits(device.fingerprint()));
    }
    lines
}

pub fn space_change_line(change: &RecordChange) -> String {
    let mut parts = vec![match change.signed_by_recovery {
        true => super::SPACE_CHANGED_BY_RECOVERY.as_str().to_owned(),
        false => super::space_changed_by(change.signer.fingerprint()),
    }];
    parts.extend(
        change
            .recovery_changed
            .then(|| super::COMMON_THE_RECOVERY_CODE_WAS_CHANGED.as_str().to_owned()),
    );
    parts.extend(change.removed.iter().map(|device| super::space_change_removed(&device.label)));
    parts.join(", ")
}
