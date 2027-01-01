use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gitvane_core::space_service::{
    CodeSharing, ConflictedDocument, RepositoryLink, SpaceAccountName, SpaceDeletion,
};
use shared_errors::Error;
use shared_types::gitvane_account::GitVaneConnectionState;
use shared_types::{SpaceDevice, SpaceRole};
use team_docs::{DeviceId, RecordId, Seat, SpaceId, Zeroizing};
use workspace_runtime::space_admin::{PastedDevice, Removal};

use crate::copy;
use crate::model::ManagedPage;

pub type SpaceSecret = Zeroizing<String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceState {
    Waiting,
    Synced,
    Busy,
    Failed,
}

#[derive(Debug)]
pub struct SpaceRow {
    pub space: SpaceId,
    pub admin: bool,
    pub linked_repositories: usize,
    pub devices: Vec<(DeviceId, SpaceDevice)>,
    pub accounts: BTreeMap<String, SpaceAccountName>,
    pub conflicts: Vec<ConflictedDocument>,
    pub removed_trusted: Vec<(DeviceId, SpaceDevice)>,
    pub removed_members: Vec<(DeviceId, SpaceDevice)>,
    pub code_index: CodeSharing,
}

impl SpaceRow {
    pub fn member_of(&self, own: Option<DeviceId>) -> Option<&str> {
        let entry = self.devices.iter().find(|(device, _)| Some(*device) == own);
        entry.map(|(_, entry)| entry.member_id.as_str())
    }

    pub fn seats(&self, own: Option<DeviceId>) -> Vec<(Seat, String)> {
        let own_member = self.member_of(own);
        let others = self
            .devices
            .iter()
            .filter(|(_, entry)| {
                entry.role != SpaceRole::Recovery && Some(entry.member_id.as_str()) != own_member
            })
            .map(|(device, entry)| {
                (Seat::SameMemberAs(*device), copy::space_seat_same_member(&entry.label, *device))
            });
        [
            (Seat::NewMember, copy::SPACE_SEAT_NEW_MEMBER.to_owned()),
            (Seat::Owner, copy::SPACE_SEAT_OWN_DEVICE.to_owned()),
        ]
        .into_iter()
        .chain(others)
        .collect()
    }
}

#[derive(Debug)]
pub struct SpaceOverview {
    pub account: GitVaneConnectionState,
    pub device: Option<DeviceId>,
    pub spaces: Vec<SpaceRow>,
    pub elsewhere: Option<Vec<SpaceId>>,
    pub failures: Vec<Error>,
}

#[derive(Clone)]
pub enum SpaceStep {
    Create,
    JoinName,
    JoinCode { own_code: SpaceSecret },
    JoinConfirm { inviter: DeviceId, replaces_stored: bool },
    AddDevice { space: SpaceId, seats: Vec<(Seat, String)> },
    Admit { space: SpaceId, device: Arc<PastedDevice>, seats: Vec<(Seat, String)> },
    Admitted { code: SpaceSecret },
    RecoveryCode { space: SpaceId, code: SpaceSecret, forced: bool },
    RecoverCode { space: SpaceId },
    RecoverName,
    Remove { space: SpaceId, removal: Removal, label: String, own: bool },
    Delete { space: SpaceId, deletion: SpaceDeletion },
    TakeVersion { space: SpaceId, document: String, scope: String },
    DropTrust { space: SpaceId, device: DeviceId, label: String },
    Link { path: String, spaces: Vec<SpaceId>, moves_from: Option<SpaceId>, clones: Vec<String> },
    Unlink { path: String, allow_git: bool },
}

impl SpaceStep {
    pub fn link(path: &str, spaces: Vec<SpaceId>) -> Self {
        Self::Link { path: path.to_owned(), spaces, moves_from: None, clones: Vec::new() }
    }
}

#[derive(Clone)]
pub enum SpaceAction {
    Open(SpaceStep),
    NewRecoveryCode(SpaceId),
    Delete(SpaceId),
    OpenSettings(ManagedPage),
    Reload,
    Sync(SpaceId),
    MarkSeen(SpaceId, RecordId),
    AnswerProgrammes(SpaceId, bool),
    ShareProgrammes { space: SpaceId, path: String, shared: bool },
    ShareCodeIndex(SpaceId, bool),
    Edit(SpaceSecret),
    Choose(usize),
    ToggleConfirmed,
    SaveCode,
    Submit,
    Close,
}

pub struct SpaceDialog {
    pub step: SpaceStep,
    pub text: SpaceSecret,
    pub choice: Option<usize>,
    pub confirmed: bool,
    pub busy: bool,
}

impl SpaceDialog {
    pub fn new(step: SpaceStep) -> Self {
        Self { step, text: SpaceSecret::default(), choice: None, confirmed: false, busy: false }
    }

    pub fn locked(&self) -> bool {
        self.busy || matches!(self.step, SpaceStep::RecoveryCode { forced: true, .. })
    }

    pub fn shown_code(&self) -> Option<&SpaceSecret> {
        match &self.step {
            SpaceStep::JoinCode { own_code: code }
            | SpaceStep::Admitted { code }
            | SpaceStep::RecoveryCode { code, .. } => Some(code),
            _ => None,
        }
    }

    pub fn can_submit(&self) -> bool {
        let lines = copy::space_step(&self.step);
        let typed = match &self.step {
            SpaceStep::Delete { space, .. } => self.text.trim() == copy::space_short_id(*space),
            _ => lines.field.is_none() || !self.text.trim().is_empty(),
        };
        let chosen = self.choice.is_some()
            || !matches!(self.step, SpaceStep::Admit { .. } | SpaceStep::Link { .. });
        typed && chosen && (self.confirmed || lines.confirm.is_none()) && !self.busy
    }

    pub fn choose(&mut self, index: usize) {
        self.choice = Some(index);
        if let SpaceStep::Link { moves_from, clones, .. } = &mut self.step {
            (*moves_from, *clones) = (None, Vec::new());
            self.confirmed = false;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkBlock {
    NoRepository,
    NoSpace,
    Reading,
    Linked,
}

#[derive(Default)]
pub struct SpacesModel {
    pub overview: Option<SpaceOverview>,
    pub dialog: Option<SpaceDialog>,
    pub loading: bool,
    pub states: HashMap<SpaceId, SpaceState>,
    pub links: HashMap<String, RepositoryLink>,
    pub open: Option<String>,
}

impl SpacesModel {
    pub fn device(&self) -> Option<DeviceId> {
        self.overview.as_ref().and_then(|overview| overview.device)
    }

    pub fn spaces(&self) -> &[SpaceRow] {
        self.overview.as_ref().map_or(&[], |overview| overview.spaces.as_slice())
    }

    pub fn space_ids(&self) -> Vec<SpaceId> {
        self.spaces().iter().map(|space| space.space).collect()
    }

    pub fn link_offer(&self) -> Result<SpaceStep, LinkBlock> {
        let path = self.open.as_ref().ok_or(LinkBlock::NoRepository)?;
        let spaces = self.space_ids();
        match self.links.get(path) {
            None => Err(LinkBlock::Reading),
            Some(RepositoryLink::Linked { .. }) => Err(LinkBlock::Linked),
            Some(_) if spaces.is_empty() => Err(LinkBlock::NoSpace),
            Some(_) => Ok(SpaceStep::link(path, spaces)),
        }
    }

    pub fn device_name(&self, device: DeviceId) -> String {
        let mut known = self.spaces().iter().flat_map(|row| &row.devices);
        match known.find(|(id, _)| *id == device) {
            Some((_, entry)) => copy::space_device(&entry.label, device),
            None => device.fingerprint(),
        }
    }
}
