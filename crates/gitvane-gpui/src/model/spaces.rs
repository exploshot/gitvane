use std::collections::HashMap;
use std::sync::Arc;

use gitvane_core::space_service::RepositoryLink;
use gpui::SharedString;
use shared_errors::Error;
use shared_types::SpaceRole;
use shared_types::gitvane_account::GitVaneConnectionState;
use team_docs::{DeviceId, RecordId, Seat, SpaceId, Zeroizing};
use workspace_runtime::space_admin::{PastedDevice, Removal};
use workspace_runtime::space_link::LinkOutcome;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceMember {
    pub device: DeviceId,
    pub member: String,
    pub role: SpaceRole,
    pub label: SharedString,
}

#[derive(Debug)]
pub struct SpaceRow {
    pub space: SpaceId,
    pub admin: bool,
    pub owner: Option<bool>,
    pub linked_repositories: usize,
    pub pending_change: bool,
    pub devices: Vec<SpaceMember>,
}

impl SpaceRow {
    pub fn member_of(&self, device: Option<DeviceId>) -> Option<&str> {
        self.devices
            .iter()
            .find(|entry| Some(entry.device) == device)
            .map(|entry| entry.member.as_str())
    }

    pub fn has_recovery_code(&self) -> bool {
        self.devices.iter().any(|entry| entry.role == SpaceRole::Recovery)
    }

    fn seats(&self, own: Option<DeviceId>) -> Vec<(Seat, SharedString)> {
        let own_member = self.member_of(own);
        let mut named: Vec<&str> = own_member.into_iter().collect();
        let mut seats = vec![
            (Seat::NewMember, copy::SPACE_SEAT_NEW_MEMBER.into()),
            (Seat::Owner, copy::SPACE_SEAT_OWN_DEVICE.into()),
        ];
        for entry in self.devices.iter().filter(|entry| entry.role != SpaceRole::Recovery) {
            if !named.contains(&entry.member.as_str()) {
                named.push(&entry.member);
                let line = copy::space_seat_same_member(&entry.label, entry.device);
                seats.push((Seat::SameMemberAs(entry.device), line.into()));
            }
        }
        seats
    }
}

#[derive(Debug)]
pub struct SpaceOverview {
    pub account: GitVaneConnectionState,
    pub device: Option<DeviceId>,
    pub spaces: Vec<SpaceRow>,
    pub elsewhere: Vec<SpaceId>,
    pub failures: Vec<Error>,
}

#[derive(Clone)]
pub enum SpaceStep {
    Create,
    JoinName,
    JoinCode { own_code: SpaceSecret },
    JoinConfirm { inviter: DeviceId, replaces_stored: bool },
    AddDevice { space: SpaceId },
    Admit { space: SpaceId, device: Arc<PastedDevice>, seats: Vec<(Seat, SharedString)> },
    Admitted { code: SpaceSecret },
    RecoveryCode { space: SpaceId, code: Option<SpaceSecret>, forced: bool },
    RecoverCode { space: SpaceId },
    RecoverName { space: SpaceId },
    Remove { space: SpaceId, removal: Removal, label: SharedString, own: bool },
    Delete { space: SpaceId, owner: Option<bool> },
    Link { path: String, spaces: Vec<SpaceId>, moves_from: Option<SpaceId>, clones: Vec<String> },
    Unlink { path: String },
    AllowGit { path: String },
}

#[derive(Clone)]
pub enum SpaceAction {
    Open(SpaceStep),
    OpenSettings(ManagedPage),
    NewRecoveryCode(SpaceId),
    Reload,
    Sync(SpaceId),
    MarkSeen(SpaceId, RecordId),
    Edit(SpaceSecret),
    Choose(usize),
    ToggleConfirmed,
    Copy,
    Submit,
    Close,
}

pub struct SpaceDialog {
    step: SpaceStep,
    text: SpaceSecret,
    choice: Option<usize>,
    confirmed: bool,
    busy: bool,
}

impl SpaceDialog {
    pub fn new(step: SpaceStep) -> Self {
        Self { step, text: SpaceSecret::default(), choice: None, confirmed: false, busy: false }
    }

    pub fn step(&self) -> &SpaceStep {
        &self.step
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn choice(&self) -> Option<usize> {
        self.choice
    }

    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn locked(&self) -> bool {
        self.busy || matches!(self.step, SpaceStep::RecoveryCode { forced: true, .. })
    }

    pub fn shown_code(&self) -> Option<&SpaceSecret> {
        match &self.step {
            SpaceStep::JoinCode { own_code } => Some(own_code),
            SpaceStep::Admitted { code } => Some(code),
            SpaceStep::RecoveryCode { code, .. } => code.as_ref(),
            _ => None,
        }
    }

    pub fn ends_on_failure(&self) -> bool {
        matches!(
            self.step,
            SpaceStep::JoinConfirm { .. }
                | SpaceStep::RecoverName { .. }
                | SpaceStep::RecoveryCode { code: None, .. }
                | SpaceStep::RecoveryCode { forced: true, .. }
        )
    }

    pub fn can_submit(&self) -> bool {
        let answered = match &self.step {
            SpaceStep::Create
            | SpaceStep::JoinName
            | SpaceStep::JoinCode { .. }
            | SpaceStep::AddDevice { .. }
            | SpaceStep::RecoverCode { .. }
            | SpaceStep::RecoverName { .. } => !self.text.trim().is_empty(),
            SpaceStep::JoinConfirm { .. } => self.confirmed,
            SpaceStep::Admit { .. } => self.confirmed && self.choice.is_some(),
            SpaceStep::RecoveryCode { code, .. } => self.confirmed && code.is_some(),
            SpaceStep::Delete { space, .. } => self.text.trim() == copy::space_short_id(*space),
            SpaceStep::Link { moves_from, clones, .. } => {
                let asked = moves_from.is_some() || !clones.is_empty();
                self.choice.is_some() && (self.confirmed || !asked)
            }
            SpaceStep::Admitted { .. }
            | SpaceStep::Remove { .. }
            | SpaceStep::Unlink { .. }
            | SpaceStep::AllowGit { .. } => true,
        };
        answered && !self.busy
    }

    pub fn edit(&mut self, text: SpaceSecret) {
        if !self.busy {
            self.text = text;
        }
    }

    pub fn toggle_confirmed(&mut self) {
        if !self.busy {
            self.confirmed = !self.confirmed;
        }
    }

    pub fn choose(&mut self, index: usize) {
        if self.busy {
            return;
        }
        self.choice = Some(index);
        if let SpaceStep::Link { moves_from, clones, .. } = &mut self.step {
            *moves_from = None;
            clones.clear();
            self.confirmed = false;
        }
    }

    pub fn ask_about_move(&mut self, from: SpaceId) {
        if let SpaceStep::Link { moves_from, .. } = &mut self.step {
            *moves_from = Some(from);
            self.confirmed = false;
        }
    }

    pub fn ask_about_clones(&mut self, outcome: LinkOutcome) {
        if let SpaceStep::Link { clones, .. } = &mut self.step {
            let unknown = outcome.unknown_root.iter().map(|path| copy::space_unknown_clone(path));
            *clones = outcome.same_root.into_iter().chain(unknown).collect();
            self.confirmed = false;
        }
    }
}

#[derive(Default)]
pub struct SpacesModel {
    pub overview: Option<SpaceOverview>,
    pub dialog: Option<SpaceDialog>,
    pub loading: bool,
    states: HashMap<SpaceId, SpaceState>,
    links: HashMap<String, RepositoryLink>,
}

impl SpacesModel {
    pub fn device(&self) -> Option<DeviceId> {
        self.overview.as_ref().and_then(|overview| overview.device)
    }

    pub fn spaces(&self) -> &[SpaceRow] {
        self.overview.as_ref().map_or(&[], |overview| overview.spaces.as_slice())
    }

    pub fn seats(&self, space: SpaceId) -> Vec<(Seat, SharedString)> {
        let own = self.device();
        let row = self.spaces().iter().find(|row| row.space == space);
        row.map_or_else(Vec::new, |row| row.seats(own))
    }

    pub fn state(&self, row: &SpaceRow) -> SpaceState {
        match self.states.get(&row.space) {
            Some(SpaceState::Synced) if row.pending_change => SpaceState::Waiting,
            Some(state) => *state,
            None => SpaceState::Waiting,
        }
    }

    pub fn set_state(&mut self, space: SpaceId, state: SpaceState) {
        self.states.insert(space, state);
    }

    pub fn link(&self, path: &str) -> Option<RepositoryLink> {
        self.links.get(path).copied()
    }

    pub fn set_link(&mut self, path: String, link: RepositoryLink) {
        self.links.insert(path, link);
    }
}
