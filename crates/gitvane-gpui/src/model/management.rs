use std::collections::BTreeSet;
use std::path::Path;

use gpui::{Pixels, Point};
use shared_errors::Error;
use shared_types::{
    AgentLeaseStatus, AgentWorktreeLease, BranchContentVerdict, BranchCreateRequest,
    BranchHealthReason, BranchHealthRow, BranchHygieneEntry, BranchHygieneReport,
    BranchHygieneVerdict, BranchRef, BranchRemovalRequest, DestructiveOperation, RefKind,
    RemoteEntry, StashApplyRequest, StashDropRequest, StashEntry, StashPopRequest,
    StashSaveRequest, SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry, SubmoduleHead,
    SubmoduleIndexPin, SubmoduleInspection, SubmoduleListing, SubmoduleMetadata,
    SubmoduleOpenFailure, SubmodulePin, SubmodulePresence, SubmoduleRefusal, SubmoduleUrlScheme,
    SubtreeAddRequest, SubtreeEntry, SubtreeListing, SubtreePullRequest, SubtreePushRequest,
    Worktree, WorktreeRemoveWithBranchRequest, WorktreeUnavailableReason,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::team_document_sync::TeamDocumentSyncRequest;
use workspace_runtime::team_identity::RebindPlan;

use super::Listing;
use super::consequence::{ConsequenceRead, ConsequenceView};
use super::context_menu::ContextTarget;
use super::form_focus::FieldFocus;
use super::rebase::short_oid;
use super::submodule_history::{SubmoduleHistory, SubmodulePage};
use crate::copy;
use crate::element_ids;

const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";

pub const DEFAULT_STALE_AFTER_DAYS: u32 = 30;
const MIN_STALE_AFTER_DAYS: u32 = 1;
const MAX_STALE_AFTER_DAYS: u32 = 3650;
const FORBIDDEN_NAME_CHARACTERS: [char; 2] = ['/', '\\'];
const HIDDEN_NAME_PREFIX: char = '.';
const SUBTREE_DEFAULT_REF: &str = "HEAD";
const WORKTREE_REMOVE_WITHOUT_FORCE: u8 = 0;
const WORKTREE_REMOVE_OVERRIDE_DIRTY: u8 = 1;
const MANAGEMENT_FIELD_COUNT: usize = 3;
pub const PRIMARY_FIELD: usize = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftEdit {
    pub index: usize,
    pub text: String,
}
const SECONDARY_FIELD: usize = 1;
const TERTIARY_FIELD: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagementTab {
    Worktrees,
    Stashes,
    Submodules,
    Subtrees,
    BranchHealth,
    Remotes,
    TeamDocuments,
}

impl ManagementTab {
    pub const ALL: [Self; 7] = [
        Self::Worktrees,
        Self::Stashes,
        Self::Submodules,
        Self::Subtrees,
        Self::BranchHealth,
        Self::Remotes,
        Self::TeamDocuments,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Worktrees => copy::MANAGE_WORKTREES,
            Self::Stashes => copy::MANAGE_STASHES,
            Self::Submodules => copy::MANAGE_SUBMODULES,
            Self::Subtrees => copy::MANAGE_SUBTREES,
            Self::BranchHealth => copy::MANAGE_BRANCH_HEALTH,
            Self::Remotes => copy::MANAGE_REMOTES,
            Self::TeamDocuments => copy::MANAGE_TEAM_DOCUMENTS,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Worktrees => element_ids::SLUG_WORKTREES,
            Self::Stashes => element_ids::SLUG_STASHES,
            Self::Submodules => element_ids::SLUG_SUBMODULES,
            Self::Subtrees => element_ids::SLUG_SUBTREES,
            Self::BranchHealth => element_ids::SLUG_BRANCH_HEALTH,
            Self::Remotes => element_ids::SLUG_REMOTES,
            Self::TeamDocuments => element_ids::SLUG_TEAM_DOCUMENTS,
        }
    }

    pub fn input(self) -> Option<ManagementInput> {
        let (fields, option, submit_label, submit) = match self {
            Self::Stashes => (
                STASH_FIELDS,
                Some(copy::STASH_INCLUDE_UNTRACKED),
                copy::ACTION_STASH_CHANGES,
                ManagementAction::SaveStash,
            ),
            Self::Remotes => (REMOTE_FIELDS, None, copy::REMOTE_ADD, ManagementAction::AddRemote),
            Self::TeamDocuments => (
                TEAM_DOCUMENT_FIELDS,
                Some(copy::TEAM_DOCUMENT_TAKE_OWNERSHIP),
                copy::TEAM_DOCUMENT_SYNC,
                ManagementAction::SyncTeamDocument,
            ),
            Self::Subtrees => (
                SUBTREE_FIELDS,
                Some(copy::SUBTREE_SQUASH),
                copy::ACTION_ADD_SUBTREE,
                ManagementAction::AddSubtree,
            ),
            Self::BranchHealth => {
                (HEALTH_FIELDS, None, copy::HEALTH_DAYS_APPLY, ManagementAction::SetStaleDays)
            }
            Self::Worktrees | Self::Submodules => return None,
        };
        let secondary =
            if self == Self::TeamDocuments { TEAM_DOCUMENT_ACTIONS } else { Default::default() };
        Some(ManagementInput { fields, option_label: option, submit_label, submit, secondary })
    }
}

const fn field(label: &'static str, placeholder: &'static str) -> ManagementField {
    ManagementField { label, placeholder }
}

const STASH_FIELDS: &[ManagementField] =
    &[field(copy::FIELD_MESSAGE, copy::STASH_MESSAGE_PLACEHOLDER)];
const BRANCH_FIELDS: &[ManagementField] = &[field(copy::FIELD_NAME, copy::BRANCH_NAME_PLACEHOLDER)];
pub const BRANCH_INPUT: ManagementInput = ManagementInput {
    fields: BRANCH_FIELDS,
    option_label: None,
    submit_label: copy::BRANCH_CREATE,
    submit: ManagementAction::CreateBranch,
    secondary: &[],
};
const REMOTE_FIELDS: &[ManagementField] = &[
    field(copy::FIELD_NAME, copy::REMOTE_NAME_PLACEHOLDER),
    field(copy::FIELD_URL, copy::REMOTE_URL_PLACEHOLDER),
];
const TEAM_DOCUMENT_ACTIONS: &[(&str, ManagementAction)] = &[
    (copy::TEAM_DOCUMENT_REBIND, ManagementAction::RebindTeamDocument),
    (copy::TEAM_DOCUMENT_CREATE, ManagementAction::CreateTeamDocument),
];
const TEAM_DOCUMENT_FIELDS: &[ManagementField] = &[
    field(copy::FIELD_DOCUMENT, copy::TEAM_DOCUMENT_PLACEHOLDER),
    field(copy::FIELD_REMOTE, copy::REMOTE_NAME_PLACEHOLDER),
];
const SUBTREE_FIELDS: &[ManagementField] = &[
    field(copy::FIELD_PREFIX, copy::SUBTREE_PREFIX_PLACEHOLDER),
    field(copy::FIELD_REPOSITORY, copy::REMOTE_URL_PLACEHOLDER),
    field(copy::FIELD_REF, copy::SUBTREE_REF_PLACEHOLDER),
];
const HEALTH_FIELDS: &[ManagementField] =
    &[field(copy::FIELD_STALE_DAYS, copy::HEALTH_DAYS_PLACEHOLDER)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagementField {
    pub label: &'static str,
    pub placeholder: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagementInput {
    pub fields: &'static [ManagementField],
    pub option_label: Option<&'static str>,
    pub submit_label: &'static str,
    pub submit: ManagementAction,
    pub secondary: &'static [(&'static str, ManagementAction)],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagementAction {
    Open(ManagementTab),
    Close,
    ToggleOption,
    SaveStash,
    CreateBranch,
    DismissBranchForm,
    AddRemote,
    SyncTeamDocument,
    CreateTeamDocument,
    RebindTeamDocument,
    RenameRemote(usize),
    RemoveRemote(usize),
    RemoveWorktree(usize),
    ForceRemoveWorktree(usize),
    RemoveWorktreeWithBranch(usize),
    OpenWorktree(usize),
    WorktreeMenu(usize, Point<Pixels>),
    PruneWorktrees,
    BreakLease(usize),
    ApplyStash(usize),
    PopStash(usize),
    DropStash(usize),
    RemoveBranch(usize),
    ToggleHealthSelection(usize),
    SetHealthBaseMenu(bool),
    PickHealthBase(usize),
    OpenHealthGraph(usize),
    SetStaleDays,
    RemoveSelected,
    InspectSubmodule(usize),
    InitSubmodule(usize),
    SyncSubmoduleUrl(usize),
    UpdateSubmodule(usize),
    RemoveSubmodule(usize),
    OpenSubmodule(usize),
    CheckoutSubmoduleCommit(usize),
    CloseInspection,
    CopyOid(usize),
    PullSubtree(usize),
    PushSubtree(usize),
    SubmitSubtree,
    RefreshSubmodules,
    AddSubtree,
    ToggleSubtreeForm,
    CopySubtreeSplit(usize),
    CopySubtreeLastSync(usize),
    Confirm,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementRow {
    pub label: String,
    pub detail: String,
    pub actions: Vec<(ManagementAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthTableRow {
    pub label: String,
    pub status: String,
    pub age: String,
    pub ahead: String,
    pub behind: String,
    pub debt: String,
    pub actions: Vec<(ManagementAction, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectorField {
    pub label: &'static str,
    pub value: String,
    pub copy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleInspectorView {
    pub path: String,
    pub subtitle: String,
    pub fields: Vec<InspectorField>,
    pub actions: Vec<(ManagementAction, &'static str)>,
    pub head_pin: Option<String>,
    pub index_pin: Option<String>,
    pub checked_out: Option<String>,
    pub unavailable: Option<String>,
    pub checkout_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagementBody {
    Loading,
    Notice(&'static str),
    Rows(Vec<ManagementRow>),
    Incomplete(Vec<ManagementRow>),
    Health { controls: ManagementRow, rows: Vec<HealthTableRow> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtreeMode {
    Pull,
    Push,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubtreeDraft {
    Add,
    Existing { mode: SubtreeMode, prefix: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagementRefusal {
    EmptyName,
    InvalidName,
    NoParent,
    NoSubtreeRemote,
    SubtreeIndex,
    NoSplitCommit,
    SubtreeSpec,
    TeamDocumentSpec,
    PushBranchRequired,
    RemoteSpec,
    RemoteName,
    StaleDays,
    NoRemovableSelection,
}

impl ManagementRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::EmptyName => copy::REFUSAL_NAME_EMPTY,
            Self::InvalidName => copy::REFUSAL_NAME_INVALID,
            Self::NoParent => copy::REFUSAL_NO_PARENT,
            Self::NoSubtreeRemote => copy::REFUSAL_NO_SUBTREE_REMOTE,
            Self::SubtreeIndex => copy::REFUSAL_SUBTREE_INDEX,
            Self::NoSplitCommit => copy::REFUSAL_NO_SPLIT_COMMIT,
            Self::SubtreeSpec => copy::REFUSAL_SUBTREE_SPEC,
            Self::TeamDocumentSpec => copy::REFUSAL_TEAM_DOCUMENT_SPEC,
            Self::PushBranchRequired => copy::REFUSAL_SUBTREE_PUSH_BRANCH,
            Self::RemoteSpec => copy::REFUSAL_REMOTE_SPEC,
            Self::RemoteName => copy::REFUSAL_REMOTE_NAME,
            Self::StaleDays => copy::REFUSAL_STALE_DAYS,
            Self::NoRemovableSelection => copy::REFUSAL_NO_REMOVABLE_SELECTION,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConsequenceRequest {
    pub operation: DestructiveOperation,
    pub worktree_path: String,
    pub generation: u64,
}

#[derive(Debug, Clone)]
struct TrackedConsequence {
    worktree_path: String,
    generation: u64,
    view: ConsequenceView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementConfirmation {
    pub title: &'static str,
    pub warning: &'static str,
    pub confirm: &'static str,
    pub subject: String,
}

impl ManagementConfirmation {
    pub fn revoke_consent(destination: String) -> Self {
        Self {
            title: copy::ENGINE_REVOKE_TITLE,
            warning: copy::ENGINE_REVOKE_WARNING,
            confirm: copy::ENGINE_REVOKE_CONFIRM,
            subject: destination,
        }
    }

    pub fn revoke_companion(name: String) -> Self {
        Self {
            title: copy::COMPANION_REVOKE_TITLE,
            warning: copy::COMPANION_REVOKE_WARNING,
            confirm: copy::COMPANION_REVOKE_CONFIRM,
            subject: name,
        }
    }

    pub fn remove_tracker(label: String) -> Self {
        Self {
            title: copy::REPO_SETTINGS_REMOVE_TRACKER_TITLE,
            warning: copy::REPO_SETTINGS_REMOVE_TRACKER_WARNING,
            confirm: copy::ACTION_DISCONNECT,
            subject: label,
        }
    }
}

pub fn stash_plan(message: &str, include_untracked: bool) -> ManagementPlan {
    let message = message.trim();
    ManagementPlan {
        operation: MutationOperation::SaveStash {
            request: StashSaveRequest {
                message: (!message.is_empty()).then(|| message.to_owned()),
                include_untracked,
                keep_index: false,
            },
        },
        job: copy::JOB_SAVING_STASH,
        failure: copy::STASH_SAVE_FAILED,
    }
}

#[derive(Debug, Clone)]
pub struct ManagementPlan {
    pub operation: MutationOperation,
    pub job: &'static str,
    pub failure: &'static str,
}

#[derive(Debug, Clone)]
pub struct RequestPlan<R> {
    pub request: R,
    pub job: &'static str,
    pub failure: &'static str,
}

pub type TeamDocumentSyncPlan = RequestPlan<TeamDocumentSyncRequest>;
pub type TeamDocumentNamePlan = RequestPlan<String>;
pub type SubtreePushPlan = RequestPlan<SubtreePushRequest>;

#[derive(Debug, Clone)]
pub enum SubtreeSubmission {
    Mutate(ManagementPlan),
    Push(SubtreePushPlan),
}

#[derive(Debug, Clone)]
pub struct ManagementBatch {
    pub operations: Vec<MutationOperation>,
    pub skip_labels: Vec<String>,
    pub job: &'static str,
    pub failure: &'static str,
}

impl From<ManagementPlan> for ManagementBatch {
    fn from(plan: ManagementPlan) -> Self {
        Self {
            operations: vec![plan.operation],
            skip_labels: Vec::new(),
            job: plan.job,
            failure: plan.failure,
        }
    }
}

struct SubtreeTarget {
    prefix: String,
    remote_url: String,
    git_ref: String,
    drafted: bool,
}

#[derive(Debug)]
struct HealthControls {
    base: Option<String>,
    stale_days: u32,
    selected: BTreeSet<String>,
    base_menu: Option<Vec<(String, String)>>,
}

impl Default for HealthControls {
    fn default() -> Self {
        Self {
            base: None,
            stale_days: DEFAULT_STALE_AFTER_DAYS,
            selected: BTreeSet::new(),
            base_menu: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    RemoveWorktree(usize),
    ForceRemoveWorktree(usize),
    RemoveWorktreeWithBranch(usize),
    Prune,
    BreakLease(usize),
    DropStash(usize),
    RemoveBranch(usize),
    RemoveSelectedBranches,
    RemoveSubmodule(usize),
    CheckoutSubmoduleCommit(usize),
    RemoveRemote(usize),
    RebindTeamDocuments,
}

#[derive(Debug, Default)]
pub struct ManagementModel {
    rebind: Option<RebindPlan>,
    tab: Option<ManagementTab>,
    drafts: [String; MANAGEMENT_FIELD_COUNT],
    focus: FieldFocus<usize>,
    option_enabled: bool,
    branch_form: Option<String>,
    subtree_draft: Option<SubtreeDraft>,
    worktrees: Option<Listing<Vec<Worktree>>>,
    leases: Option<Listing<Vec<AgentWorktreeLease>>>,
    leases_reading: bool,
    submodules: Option<Listing<SubmoduleListing>>,
    inspection: Option<SubmoduleInspection>,
    history: SubmoduleHistory,
    subtrees: Option<Listing<SubtreeListing>>,
    hygiene: Option<BranchHygieneReport>,
    health: HealthControls,
    remotes: Vec<RemoteEntry>,
    pending: Option<Pending>,
    pending_path: Option<String>,
    consequence: Option<TrackedConsequence>,
    consequence_generation: u64,
}

impl ManagementModel {
    pub fn tab(&self) -> Option<ManagementTab> {
        self.tab
    }

    pub fn open(&mut self, tab: ManagementTab) {
        self.tab = Some(tab);
        self.clear_drafts();
        self.pending = None;
        self.consequence = None;
        self.health.base_menu = None;
        match tab {
            ManagementTab::Submodules => self.inspection = None,
            ManagementTab::Worktrees => self.leases = None,
            ManagementTab::Stashes
            | ManagementTab::BranchHealth
            | ManagementTab::Subtrees
            | ManagementTab::Remotes
            | ManagementTab::TeamDocuments => {}
        }
    }

    pub fn close(&mut self) {
        *self = Self {
            remotes: std::mem::take(&mut self.remotes),
            consequence_generation: self.consequence_generation,
            worktrees: self.worktrees.take(),
            leases: self.leases.take(),
            leases_reading: self.leases_reading,
            submodules: self.submodules.take(),
            subtrees: self.subtrees.take(),
            hygiene: self.hygiene.take(),
            health: HealthControls {
                selected: BTreeSet::new(),
                base_menu: None,
                ..std::mem::take(&mut self.health)
            },
            ..Self::default()
        };
    }

    pub fn set_remotes(&mut self, remotes: Vec<RemoteEntry>) {
        self.remotes = remotes;
    }

    pub fn drafts(&self) -> &[String] {
        &self.drafts
    }

    pub fn option_enabled(&self) -> bool {
        self.option_enabled
    }

    pub fn toggle_option(&mut self) {
        self.option_enabled = !self.option_enabled;
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn clear_drafts(&mut self) {
        self.drafts = Default::default();
        self.focus = FieldFocus::on(PRIMARY_FIELD);
        self.option_enabled = false;
        self.branch_form = None;
        self.subtree_draft = None;
    }

    pub fn open_branch_form(&mut self, sha: String) {
        self.clear_drafts();
        self.branch_form = Some(sha);
    }

    pub fn close_branch_form(&mut self) {
        self.branch_form = None;
    }

    pub fn branch_form_open(&self) -> bool {
        self.branch_form.is_some()
    }

    pub fn branch_form_sha(&self) -> Option<&str> {
        self.branch_form.as_deref()
    }

    pub fn toggle_subtree_form(&mut self) {
        let open = self.subtree_draft.is_none();
        self.clear_drafts();
        self.subtree_draft = open.then_some(SubtreeDraft::Add);
    }

    pub fn subtree_input(&self) -> Option<ManagementInput> {
        let add = ManagementTab::Subtrees.input()?;
        Some(match self.subtree_draft.as_ref()? {
            SubtreeDraft::Add => add,
            SubtreeDraft::Existing { mode: SubtreeMode::Pull, .. } => ManagementInput {
                submit_label: copy::SUBTREE_PULL,
                submit: ManagementAction::SubmitSubtree,
                ..add
            },
            SubtreeDraft::Existing { mode: SubtreeMode::Push, .. } => ManagementInput {
                option_label: None,
                submit_label: copy::SUBTREE_PUSH,
                submit: ManagementAction::SubmitSubtree,
                ..add
            },
        })
    }

    pub fn subtree_oid(&self, index: usize, last_sync: bool) -> Result<String, ManagementRefusal> {
        let entry = self.listed_subtree(index)?;
        if last_sync {
            Ok(entry.last_sync_commit.clone())
        } else {
            entry.split_commit.clone().ok_or(ManagementRefusal::NoSplitCommit)
        }
    }

    pub fn focus_field(&mut self, field: usize) {
        self.focus.set(Some(field));
    }

    pub fn edit_focused(&mut self, edit: impl FnOnce(&str) -> Option<String>) -> bool {
        self.focus
            .current()
            .and_then(|index| self.drafts.get_mut(index))
            .and_then(|slot| edit(slot).map(|text| *slot = text))
            .is_some()
    }

    pub fn set_worktrees(&mut self, worktrees: Listing<Vec<Worktree>>) {
        self.worktrees = Some(worktrees);
    }

    pub fn begin_lease_read(&mut self) {
        self.leases_reading = true;
    }

    pub fn set_leases(&mut self, leases: Listing<Vec<AgentWorktreeLease>>) {
        self.leases_reading = false;
        if self.leases.is_none() || !leases.superseded() {
            self.leases = Some(leases);
        }
    }

    pub fn set_submodules(&mut self, listing: Listing<SubmoduleListing>) -> Option<usize> {
        self.submodules = Some(listing);
        let inspected = self.inspection.as_ref()?;
        let live = self.submodules.as_ref().and_then(Listing::listed).and_then(|listing| {
            listing.entries.iter().position(|entry| entry.path == inspected.entry.path)
        });
        let Some(index) = live else {
            self.inspection = None;
            return None;
        };
        let current = self.submodule_entry(index)?;
        if *current == inspected.entry {
            return None;
        }
        self.inspection = None;
        Some(index)
    }

    fn submodule_entry(&self, index: usize) -> Option<&SubmoduleEntry> {
        self.submodules.as_ref()?.listed()?.entries.get(index)
    }

    fn inspected(&self) -> Option<(usize, &SubmoduleEntry, &SubmoduleCheckout)> {
        let inspection = self.inspection.as_ref()?;
        let index = self
            .submodules
            .as_ref()?
            .listed()?
            .entries
            .iter()
            .position(|entry| entry.path == inspection.entry.path)?;
        Some((index, self.submodule_entry(index)?, &inspection.checkout))
    }

    pub fn set_inspection(&mut self, inspection: SubmoduleInspection) -> bool {
        let reopened = self.inspected_path() != Some(inspection.entry.path.as_str());
        if reopened {
            self.history = SubmoduleHistory::default();
        }
        self.inspection = Some(inspection);
        reopened
    }

    pub fn close_inspection(&mut self) {
        self.inspection = None;
        self.history = SubmoduleHistory::default();
        if matches!(
            self.pending,
            Some(Pending::CheckoutSubmoduleCommit(_) | Pending::RemoveSubmodule(_))
        ) {
            self.pending = None;
        }
    }

    pub fn history(&self) -> &SubmoduleHistory {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut SubmoduleHistory {
        &mut self.history
    }

    pub fn submodule_history_head(&self) -> Option<String> {
        match &self.inspection.as_ref()?.checkout {
            SubmoduleCheckout::Available { head, .. } => Some(head_oid(head)?.to_owned()),
            _ => None,
        }
    }

    pub fn apply_history(&mut self, path: &str, page: SubmodulePage) {
        if self.inspected_path() == Some(path) {
            self.history.set(page);
        }
    }

    pub fn fail_history(&mut self, path: &str, error: Error) {
        if self.inspected_path() == Some(path) {
            self.history.fail(error);
        }
    }

    pub fn inspected_path(&self) -> Option<&str> {
        self.inspection.as_ref().map(|inspection| inspection.entry.path.as_str())
    }

    fn checkout_target(&self, index: usize) -> Option<String> {
        let (open, _, checkout) = self.inspected()?;
        let SubmoduleCheckout::Available { head, .. } = checkout else {
            return None;
        };
        let oid = self.history.selected()?;
        (open == index && head_oid(head) != Some(oid)).then(|| oid.to_owned())
    }

    pub fn can_checkout(&self, index: usize) -> bool {
        self.checkout_target(index).is_some()
    }

    pub fn submodule_inspector(&self) -> Option<SubmoduleInspectorView> {
        let (index, entry, checkout) = self.inspected()?;
        Some(inspector_view(index, entry, checkout))
    }

    pub fn inspector_copy(&self, field: usize) -> Option<String> {
        let (_, entry, checkout) = self.inspected()?;
        inspector_fields(entry, checkout).into_iter().nth(field)?.copy
    }

    pub fn set_subtrees(&mut self, listing: Listing<SubtreeListing>) {
        self.subtrees = Some(listing);
    }

    pub fn set_hygiene(&mut self, report: BranchHygieneReport) {
        self.health.selected.clear();
        self.hygiene = Some(report);
    }

    pub fn health_base(&self) -> Option<&str> {
        self.health.base.as_deref()
    }

    pub fn stale_after_days(&self) -> u32 {
        self.health.stale_days
    }

    pub fn apply_stale_days(&mut self) -> Result<(), ManagementRefusal> {
        let days: u32 =
            self.drafts[PRIMARY_FIELD].trim().parse().map_err(|_| ManagementRefusal::StaleDays)?;
        if !(MIN_STALE_AFTER_DAYS..=MAX_STALE_AFTER_DAYS).contains(&days) {
            return Err(ManagementRefusal::StaleDays);
        }
        self.health.stale_days = days;
        Ok(())
    }

    pub fn base_choices(&self) -> Option<&[(String, String)]> {
        self.health.base_menu.as_deref()
    }

    pub fn open_base_menu(&mut self, branches: &[BranchRef]) {
        self.health.base_menu = Some(
            local_branches(branches)
                .map(|branch| (branch.name.clone(), branch.full_name.clone()))
                .collect(),
        );
    }

    pub fn close_base_menu(&mut self) {
        self.health.base_menu = None;
    }

    pub fn base_menu_is_open(&self) -> bool {
        self.health.base_menu.is_some()
    }

    pub fn base_label(&self) -> Option<String> {
        self.hygiene.as_ref().map(|report| copy::health_base(&report.base_ref_name))
    }

    pub fn choose_base(&mut self, index: usize) -> bool {
        let chosen = self
            .health
            .base_menu
            .as_ref()
            .and_then(|menu| menu.get(index))
            .map(|(_, full_name)| full_name.clone());
        let found = chosen.is_some();
        if found {
            self.health.base = chosen;
        }
        found
    }

    pub fn health_tip(&self, index: usize) -> Option<String> {
        self.health_row_at(index)?.tip_oid.clone()
    }

    pub fn toggle_health_selection(&mut self, index: usize) {
        let name = self.hygiene.as_ref().and_then(|report| {
            let row = report.health.as_ref()?.rows.get(index)?;
            removable_entry(report, row).map(|entry| entry.branch_name.clone())
        });
        if let Some(name) = name
            && !self.health.selected.remove(&name)
        {
            self.health.selected.insert(name);
        }
    }

    pub fn request_selected_removal(&mut self) {
        if !self.health.selected.is_empty() {
            self.pending = Some(Pending::RemoveSelectedBranches);
        }
    }

    pub fn confirm_selected_removal(
        &mut self,
    ) -> Option<Result<ManagementBatch, ManagementRefusal>> {
        if self.pending != Some(Pending::RemoveSelectedBranches) {
            return None;
        }
        self.pending = None;
        Some(self.selected_removal_batch())
    }

    fn selected_removal_batch(&self) -> Result<ManagementBatch, ManagementRefusal> {
        let report = self.hygiene.as_ref().ok_or(ManagementRefusal::NoRemovableSelection)?;
        let (skip_labels, operations): (Vec<_>, Vec<_>) = self
            .selected_entries(report)
            .filter_map(|entry| {
                Some((entry.branch_name.clone(), removal_operation(report, entry)?))
            })
            .unzip();
        if operations.is_empty() {
            return Err(ManagementRefusal::NoRemovableSelection);
        }
        Ok(ManagementBatch {
            operations,
            skip_labels,
            job: copy::JOB_REMOVING_BRANCH,
            failure: copy::BRANCH_REMOVE_FAILED,
        })
    }

    fn selected_entries<'a>(
        &'a self,
        report: &'a BranchHygieneReport,
    ) -> impl Iterator<Item = &'a BranchHygieneEntry> {
        report
            .health
            .iter()
            .flat_map(|health| health.rows.iter())
            .filter(|row| self.health.selected.contains(&row.branch_name))
            .filter_map(|row| removable_entry(report, row))
    }

    fn health_row_at(&self, index: usize) -> Option<&BranchHealthRow> {
        self.hygiene.as_ref()?.health.as_ref()?.rows.get(index)
    }

    fn request_worktree(&mut self, pending: Pending, index: usize) {
        self.pending_path = self.worktree_path(index).map(str::to_owned);
        self.pending = Some(pending);
    }

    fn pending_worktree(&self, index: usize) -> Option<&Worktree> {
        let worktree = self.worktrees.as_ref()?.listed()?.get(index)?;
        (self.pending_path.as_deref() == Some(worktree.path.as_str())).then_some(worktree)
    }

    pub fn request_removal(&mut self, index: usize) {
        self.request_worktree(Pending::RemoveWorktree(index), index);
    }

    pub fn request_force_removal(&mut self, index: usize) {
        self.request_worktree(Pending::ForceRemoveWorktree(index), index);
    }

    pub fn request_removal_with_branch(&mut self, index: usize) -> Option<ConsequenceRequest> {
        self.request_worktree(Pending::RemoveWorktreeWithBranch(index), index);
        self.consequence = None;
        let worktree = self.worktrees.as_ref()?.listed()?.get(index)?;
        let operation = DestructiveOperation::RemoveWorktreeWithBranch {
            worktree_path: worktree.path.clone(),
            branch_name: worktree.branch_name.clone()?,
        };
        let worktree_path = worktree.path.clone();
        self.consequence_generation = self.consequence_generation.saturating_add(1);
        let generation = self.consequence_generation;
        self.consequence = Some(TrackedConsequence {
            worktree_path: worktree_path.clone(),
            generation,
            view: ConsequenceView::of(&ConsequenceRead::Pending),
        });
        Some(ConsequenceRequest { operation, worktree_path, generation })
    }

    pub fn set_consequence(&mut self, worktree_path: &str, generation: u64, read: ConsequenceRead) {
        match self.consequence.as_mut() {
            Some(tracked)
                if tracked.generation == generation && tracked.worktree_path == worktree_path =>
            {
                tracked.view = ConsequenceView::of(&read);
            }
            _ => {}
        }
    }

    pub fn consequence_view(&self) -> ConsequenceView {
        self.pending
            .map_or_else(ConsequenceView::none, |pending| self.consequence_view_for(pending))
    }

    fn consequence_view_for(&self, pending: Pending) -> ConsequenceView {
        let Pending::RemoveWorktreeWithBranch(index) = pending else {
            return ConsequenceView::none();
        };
        match &self.consequence {
            Some(tracked) if self.worktree_path(index) == Some(tracked.worktree_path.as_str()) => {
                tracked.view.clone()
            }
            _ => ConsequenceView::unconfirmed(),
        }
    }

    pub fn request_prune(&mut self) {
        self.pending = Some(Pending::Prune);
    }

    pub fn request_lease_break(&mut self, index: usize) {
        self.request_worktree(Pending::BreakLease(index), index);
    }

    pub fn take_lease_break(&mut self) -> Option<String> {
        let Pending::BreakLease(index) = self.pending? else {
            return None;
        };
        self.pending = None;
        self.live_lease(index).map(|lease| lease.lease_id.clone())
    }

    pub fn request_rebind(&mut self, plan: RebindPlan) {
        if self.tab == Some(ManagementTab::TeamDocuments) {
            self.rebind = Some(plan);
            self.pending = Some(Pending::RebindTeamDocuments);
        }
    }

    pub fn take_rebind(&mut self) -> Option<RebindPlan> {
        if self.pending != Some(Pending::RebindTeamDocuments) {
            return None;
        }
        self.pending = None;
        self.rebind.take()
    }

    pub fn pending_blocked(&self) -> bool {
        self.pending.is_some_and(|pending| self.blocked(pending))
    }

    fn blocked(&self, pending: Pending) -> bool {
        match pending {
            Pending::RemoveWorktree(index) | Pending::ForceRemoveWorktree(index) => {
                !self.worktree_clear(index) || self.pending_worktree(index).is_none()
            }
            Pending::RemoveWorktreeWithBranch(index) => {
                !self.worktree_clear(index)
                    || self.pending_worktree(index).is_none()
                    || !self.consequence_view_for(pending).confirmable
            }
            Pending::Prune => !self.leases_confirmed(),
            Pending::BreakLease(index) => self.pending_worktree(index).is_none(),
            Pending::DropStash(_)
            | Pending::RemoveBranch(_)
            | Pending::RemoveSelectedBranches
            | Pending::RemoveSubmodule(_)
            | Pending::CheckoutSubmoduleCommit(_)
            | Pending::RemoveRemote(_)
            | Pending::RebindTeamDocuments => false,
        }
    }

    fn leases_confirmed(&self) -> bool {
        !self.leases_reading && self.leases.as_ref().is_some_and(|leases| leases.listed().is_some())
    }

    fn worktree_clear(&self, index: usize) -> bool {
        self.leases_confirmed() && self.live_lease(index).is_none()
    }

    fn live_lease(&self, index: usize) -> Option<&AgentWorktreeLease> {
        let worktree = self.worktrees.as_ref()?.listed()?.get(index)?;
        live_lease_for(self.leases.as_ref(), worktree)
    }

    fn prunable_paths(&self) -> Vec<String> {
        self.worktrees
            .iter()
            .filter_map(Listing::listed)
            .flatten()
            .filter(|worktree| worktree.prunable)
            .map(|worktree| worktree.path.clone())
            .collect()
    }

    pub fn request_drop(&mut self, index: usize) {
        self.pending = Some(Pending::DropStash(index));
    }

    pub fn request_submodule_removal(&mut self, index: usize) {
        self.pending = Some(Pending::RemoveSubmodule(index));
    }

    pub fn request_submodule_checkout(&mut self, index: usize) {
        if self.checkout_target(index).is_some() {
            self.pending = Some(Pending::CheckoutSubmoduleCommit(index));
        }
    }

    pub fn request_branch_removal(&mut self, index: usize) {
        self.pending = Some(Pending::RemoveBranch(index));
    }

    pub fn request_remote_removal(&mut self, index: usize) {
        self.pending = Some(Pending::RemoveRemote(index));
    }

    pub fn pending_refusal(&self) -> &'static str {
        match self.pending {
            Some(
                Pending::RemoveWorktree(index)
                | Pending::ForceRemoveWorktree(index)
                | Pending::RemoveWorktreeWithBranch(index)
                | Pending::BreakLease(index),
            ) if self.pending_worktree(index).is_none() => copy::WORKTREE_ROW_CHANGED,
            _ => copy::WORKTREE_LEASE_REFUSAL,
        }
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.pending_path = None;
        self.consequence = None;
    }

    pub fn confirmation(&self, stashes: &[StashEntry]) -> Option<ManagementConfirmation> {
        match self.pending? {
            Pending::RemoveWorktree(index) => {
                let worktree = self.pending_worktree(index)?;
                Some(ManagementConfirmation {
                    title: copy::REMOVE_WORKTREE_TITLE,
                    warning: copy::REMOVE_WORKTREE_WARNING,
                    confirm: copy::ACTION_REMOVE,
                    subject: copy::remove_subject(&worktree.path),
                })
            }
            Pending::ForceRemoveWorktree(index) => {
                let worktree = self.pending_worktree(index)?;
                Some(ManagementConfirmation {
                    title: copy::FORCE_REMOVE_WORKTREE_TITLE,
                    warning: copy::FORCE_REMOVE_WORKTREE_WARNING,
                    confirm: copy::WORKTREE_FORCE_REMOVE,
                    subject: copy::remove_subject(&worktree.path),
                })
            }
            Pending::RemoveWorktreeWithBranch(index) => {
                let worktree = self.pending_worktree(index)?;
                Some(ManagementConfirmation {
                    title: copy::REMOVE_WORKTREE_BRANCH_TITLE,
                    warning: copy::REMOVE_WORKTREE_BRANCH_WARNING,
                    confirm: copy::WORKTREE_REMOVE_WITH_BRANCH,
                    subject: copy::remove_subject(&worktree.path),
                })
            }
            Pending::Prune => {
                let paths = self.prunable_paths();
                (!paths.is_empty()).then(|| ManagementConfirmation {
                    title: copy::PRUNE_TITLE,
                    warning: copy::PRUNE_WARNING,
                    confirm: copy::WORKTREES_PRUNE,
                    subject: join(paths),
                })
            }
            Pending::BreakLease(index) => {
                self.pending_worktree(index)?;
                let lease = self.live_lease(index)?;
                Some(ManagementConfirmation {
                    title: copy::LEASE_BREAK_TITLE,
                    warning: copy::LEASE_BREAK_WARNING,
                    confirm: copy::LEASE_BREAK,
                    subject: copy::lease_detail(&lease.owner, &lease.task_id),
                })
            }
            Pending::DropStash(index) => {
                let stash = stashes.get(index)?;
                Some(ManagementConfirmation {
                    title: copy::DROP_STASH_TITLE,
                    warning: copy::DROP_STASH_WARNING,
                    confirm: copy::STASH_DROP,
                    subject: copy::drop_subject(&stash_label(stash)),
                })
            }
            Pending::RemoveSubmodule(index) => Some(ManagementConfirmation {
                title: copy::REMOVE_SUBMODULE_TITLE,
                warning: copy::REMOVE_SUBMODULE_WARNING,
                confirm: copy::ACTION_REMOVE,
                subject: copy::remove_submodule_subject(&self.submodule_path(index)?),
            }),
            Pending::CheckoutSubmoduleCommit(index) => Some(ManagementConfirmation {
                title: copy::CHECKOUT_SUBMODULE_TITLE,
                warning: copy::CHECKOUT_SUBMODULE_WARNING,
                confirm: copy::SUBMODULE_CHECKOUT_COMMIT,
                subject: copy::checkout_submodule_subject(
                    &self.submodule_path(index)?,
                    &short_oid(&self.checkout_target(index)?),
                ),
            }),
            Pending::RemoveRemote(index) => {
                let remote = self.remotes.get(index)?;
                Some(ManagementConfirmation {
                    title: copy::REMOVE_REMOTE_TITLE,
                    warning: copy::REMOVE_REMOTE_WARNING,
                    confirm: copy::ACTION_REMOVE,
                    subject: copy::remove_remote_subject(&remote.name),
                })
            }
            Pending::RebindTeamDocuments => {
                let plan = self.rebind.as_ref()?;
                Some(ManagementConfirmation {
                    title: copy::REBIND_TITLE,
                    warning: copy::REBIND_WARNING,
                    confirm: copy::REBIND_CONFIRM,
                    subject: copy::rebind_subject(
                        plan.documents,
                        plan.trusted_devices,
                        &plan.unreachable,
                        &plan.repository,
                    ),
                })
            }
            Pending::RemoveBranch(index) => {
                let row = self.health_row_at(index)?;
                Some(ManagementConfirmation {
                    title: copy::REMOVE_BRANCH_TITLE,
                    warning: copy::REMOVE_BRANCH_WARNING,
                    confirm: copy::HEALTH_REMOVE,
                    subject: copy::remove_branch_subject(&row.branch_name),
                })
            }
            Pending::RemoveSelectedBranches => Some(ManagementConfirmation {
                title: copy::REMOVE_BRANCHES_TITLE,
                warning: copy::REMOVE_BRANCH_WARNING,
                confirm: copy::HEALTH_REMOVE_SELECTED,
                subject: copy::remove_branches_subject(self.health.selected.len()),
            }),
        }
    }

    pub fn confirm(&mut self, stashes: &[StashEntry]) -> Option<ManagementPlan> {
        let pending = self.pending?;
        if self.blocked(pending) {
            return None;
        }
        self.pending = None;
        self.consequence = None;
        match pending {
            Pending::RemoveWorktree(index) => {
                self.worktrees.as_ref()?.listed()?.get(index).map(remove_worktree_plan)
            }
            Pending::ForceRemoveWorktree(index) => {
                self.worktrees.as_ref()?.listed()?.get(index).map(|worktree| {
                    remove_worktree_plan_forced(worktree, WORKTREE_REMOVE_OVERRIDE_DIRTY)
                })
            }
            Pending::RemoveWorktreeWithBranch(index) => {
                let worktree = self.worktrees.as_ref()?.listed()?.get(index)?;
                Some(ManagementPlan {
                    operation: MutationOperation::RemoveWorktreeWithBranch {
                        request: WorktreeRemoveWithBranchRequest {
                            worktree_path: worktree.path.clone(),
                            branch_name: worktree.branch_name.clone()?,
                        },
                        force: WORKTREE_REMOVE_WITHOUT_FORCE,
                    },
                    job: copy::JOB_REMOVING_WORKTREE_WITH_BRANCH,
                    failure: copy::WORKTREE_REMOVE_WITH_BRANCH_FAILED,
                })
            }
            Pending::Prune => Some(ManagementPlan {
                operation: MutationOperation::PruneWorktrees { abandon_cleanup: None },
                job: copy::JOB_PRUNING_WORKTREES,
                failure: copy::WORKTREES_PRUNE_FAILED,
            }),
            Pending::BreakLease(_) | Pending::RebindTeamDocuments => None,
            Pending::DropStash(index) => stashes.get(index).map(drop_stash_plan),
            Pending::RemoveBranch(index) => self.branch_removal_plan(index),
            Pending::RemoveSelectedBranches => None,
            Pending::RemoveRemote(index) => self.remotes.get(index).map(remove_remote_plan),
            Pending::RemoveSubmodule(index) => {
                self.submodule_plan(ManagementAction::RemoveSubmodule(index))
            }
            Pending::CheckoutSubmoduleCommit(index) => {
                self.submodule_plan(ManagementAction::CheckoutSubmoduleCommit(index))
            }
        }
    }

    fn branch_removal_plan(&self, index: usize) -> Option<ManagementPlan> {
        let report = self.hygiene.as_ref()?;
        let row = report.health.as_ref()?.rows.get(index)?;
        let entry = removable_entry(report, row)?;
        Some(ManagementPlan {
            operation: removal_operation(report, entry)?,
            job: copy::JOB_REMOVING_BRANCH,
            failure: copy::BRANCH_REMOVE_FAILED,
        })
    }

    pub fn create_branch(&self, start_point: &str) -> Result<ManagementPlan, ManagementRefusal> {
        let name = self.drafts[PRIMARY_FIELD].trim();
        if name.is_empty() {
            return Err(ManagementRefusal::EmptyName);
        }
        let name = single_word(name).ok_or(ManagementRefusal::InvalidName)?;
        Ok(ManagementPlan {
            operation: MutationOperation::CreateBranch {
                request: BranchCreateRequest {
                    branch_name: name.to_owned(),
                    start_point: start_point.to_owned(),
                },
            },
            job: copy::JOB_CREATING_BRANCH,
            failure: copy::BRANCH_CREATE_FAILED,
        })
    }

    pub fn add_remote(&self) -> Result<ManagementPlan, ManagementRefusal> {
        let (Some(name), Some(url)) =
            (single_word(&self.drafts[PRIMARY_FIELD]), single_word(&self.drafts[SECONDARY_FIELD]))
        else {
            return Err(ManagementRefusal::RemoteSpec);
        };
        Ok(ManagementPlan {
            operation: MutationOperation::AddRemote { name: name.to_owned(), url: url.to_owned() },
            job: copy::JOB_ADDING_REMOTE,
            failure: copy::REMOTE_ADD_FAILED,
        })
    }

    fn team_document_name(&self) -> Result<&str, ManagementRefusal> {
        let document =
            single_word(&self.drafts[PRIMARY_FIELD]).ok_or(ManagementRefusal::TeamDocumentSpec)?;
        git_engine::validated_team_document_identifier(document)
            .map_err(|_| ManagementRefusal::TeamDocumentSpec)?;
        Ok(document)
    }

    pub fn sync_team_document(&self) -> Result<TeamDocumentSyncPlan, ManagementRefusal> {
        let document = self.team_document_name()?;
        let remote_name = single_word(&self.drafts[SECONDARY_FIELD])
            .ok_or(ManagementRefusal::TeamDocumentSpec)?;
        Ok(RequestPlan {
            request: TeamDocumentSyncRequest {
                remote_name: remote_name.to_owned(),
                document: document.to_owned(),
                take_ownership: self.option_enabled,
            },
            job: copy::JOB_SYNCING_TEAM_DOCUMENT,
            failure: copy::TEAM_DOCUMENT_SYNC_FAILED,
        })
    }

    pub fn create_team_document(&self) -> Result<TeamDocumentNamePlan, ManagementRefusal> {
        self.name_team_document(copy::JOB_CREATING_TEAM_DOCUMENT, copy::TEAM_DOCUMENT_CREATE_FAILED)
    }

    pub fn rebind_team_document(&self) -> Result<TeamDocumentNamePlan, ManagementRefusal> {
        self.name_team_document(
            copy::JOB_PLANNING_TEAM_DOCUMENT_REBIND,
            copy::TEAM_DOCUMENT_REBIND_FAILED,
        )
    }

    fn name_team_document(
        &self,
        job: &'static str,
        failure: &'static str,
    ) -> Result<TeamDocumentNamePlan, ManagementRefusal> {
        Ok(RequestPlan { request: self.team_document_name()?.to_owned(), job, failure })
    }

    pub fn rename_remote(&self, index: usize) -> Result<ManagementPlan, ManagementRefusal> {
        let remote = self.remotes.get(index).ok_or(ManagementRefusal::RemoteName)?;
        let new_name =
            single_word(&self.drafts[PRIMARY_FIELD]).ok_or(ManagementRefusal::RemoteName)?;
        Ok(ManagementPlan {
            operation: MutationOperation::RenameRemote {
                old_name: remote.name.clone(),
                new_name: new_name.to_owned(),
            },
            job: copy::JOB_RENAMING_REMOTE,
            failure: copy::REMOTE_RENAME_FAILED,
        })
    }

    pub fn save_stash(&self) -> ManagementPlan {
        stash_plan(&self.drafts[PRIMARY_FIELD], self.option_enabled)
    }

    pub fn apply_stash(stashes: &[StashEntry], index: usize) -> Option<ManagementPlan> {
        stashes.get(index).map(apply_stash_plan)
    }

    pub fn drop_stash(stashes: &[StashEntry], index: usize) -> Option<ManagementPlan> {
        stashes.get(index).map(drop_stash_plan)
    }

    pub fn pop_stash(stashes: &[StashEntry], index: usize) -> Option<ManagementPlan> {
        stashes.get(index).map(pop_stash_plan)
    }

    pub fn submodule_plan(&self, action: ManagementAction) -> Option<ManagementPlan> {
        match action {
            ManagementAction::InitSubmodule(index) => {
                let submodule_path = self.submodule_path(index)?;
                Some(ManagementPlan {
                    operation: MutationOperation::InitSubmodule { submodule_path },
                    job: copy::JOB_INITIALISING_SUBMODULE,
                    failure: copy::SUBMODULE_INIT_FAILED,
                })
            }
            ManagementAction::SyncSubmoduleUrl(index) => {
                let submodule_path = self.submodule_path(index)?;
                Some(ManagementPlan {
                    operation: MutationOperation::SyncSubmoduleUrl { submodule_path },
                    job: copy::JOB_SYNCING_SUBMODULE_URL,
                    failure: copy::SUBMODULE_SYNC_URL_FAILED,
                })
            }
            ManagementAction::UpdateSubmodule(index) => {
                let submodule_path = self.submodule_path(index)?;
                Some(ManagementPlan {
                    operation: MutationOperation::UpdateSubmoduleToRecordedCommit {
                        submodule_path,
                    },
                    job: copy::JOB_UPDATING_SUBMODULE,
                    failure: copy::SUBMODULE_UPDATE_FAILED,
                })
            }
            ManagementAction::RemoveSubmodule(index) => {
                let submodule_path = self.submodule_path(index)?;
                Some(ManagementPlan {
                    operation: MutationOperation::RemoveSubmodule { submodule_path },
                    job: copy::JOB_REMOVING_SUBMODULE,
                    failure: copy::SUBMODULE_REMOVE_FAILED,
                })
            }
            ManagementAction::CheckoutSubmoduleCommit(index) => {
                let submodule_path = self.submodule_path(index)?;
                let commit_oid = self.checkout_target(index)?;
                Some(ManagementPlan {
                    operation: MutationOperation::CheckoutSubmoduleCommit {
                        submodule_path,
                        commit_oid,
                    },
                    job: copy::JOB_CHECKING_OUT_SUBMODULE,
                    failure: copy::SUBMODULE_CHECKOUT_FAILED,
                })
            }
            ManagementAction::Open(_)
            | ManagementAction::Close
            | ManagementAction::ToggleOption
            | ManagementAction::OpenWorktree(_)
            | ManagementAction::WorktreeMenu(..)
            | ManagementAction::SaveStash
            | ManagementAction::CreateBranch
            | ManagementAction::DismissBranchForm
            | ManagementAction::AddRemote
            | ManagementAction::SyncTeamDocument
            | ManagementAction::CreateTeamDocument
            | ManagementAction::RebindTeamDocument
            | ManagementAction::RenameRemote(_)
            | ManagementAction::RemoveRemote(_)
            | ManagementAction::RemoveWorktree(_)
            | ManagementAction::ForceRemoveWorktree(_)
            | ManagementAction::RemoveWorktreeWithBranch(_)
            | ManagementAction::PruneWorktrees
            | ManagementAction::BreakLease(_)
            | ManagementAction::ApplyStash(_)
            | ManagementAction::PopStash(_)
            | ManagementAction::DropStash(_)
            | ManagementAction::RemoveBranch(_)
            | ManagementAction::ToggleHealthSelection(_)
            | ManagementAction::SetHealthBaseMenu(_)
            | ManagementAction::PickHealthBase(_)
            | ManagementAction::OpenHealthGraph(_)
            | ManagementAction::SetStaleDays
            | ManagementAction::RemoveSelected
            | ManagementAction::InspectSubmodule(_)
            | ManagementAction::OpenSubmodule(_)
            | ManagementAction::CloseInspection
            | ManagementAction::CopyOid(_)
            | ManagementAction::PullSubtree(_)
            | ManagementAction::PushSubtree(_)
            | ManagementAction::SubmitSubtree
            | ManagementAction::RefreshSubmodules
            | ManagementAction::AddSubtree
            | ManagementAction::ToggleSubtreeForm
            | ManagementAction::CopySubtreeSplit(_)
            | ManagementAction::CopySubtreeLastSync(_)
            | ManagementAction::Confirm
            | ManagementAction::Cancel => None,
        }
    }

    fn listed_subtree(&self, index: usize) -> Result<&SubtreeEntry, ManagementRefusal> {
        self.subtrees
            .as_ref()
            .and_then(Listing::listed)
            .and_then(|listing| listing.entries.get(index))
            .ok_or(ManagementRefusal::SubtreeIndex)
    }

    fn subtree_target(&self, index: usize) -> Result<SubtreeTarget, ManagementRefusal> {
        let entry = self.listed_subtree(index)?;
        let drafted = self.drafts[PRIMARY_FIELD].trim() == entry.prefix;
        let repository = self.drafts[SECONDARY_FIELD].trim();
        let remote_url = if drafted && !repository.is_empty() {
            single_word(repository).ok_or(ManagementRefusal::SubtreeSpec)?.to_owned()
        } else {
            entry
                .remote_hint
                .clone()
                .filter(|hint| !hint.is_empty())
                .ok_or(ManagementRefusal::NoSubtreeRemote)?
        };
        let git_ref =
            if drafted { ref_word(&self.drafts[TERTIARY_FIELD])? } else { SUBTREE_DEFAULT_REF };
        Ok(SubtreeTarget {
            prefix: entry.prefix.clone(),
            remote_url,
            git_ref: git_ref.to_owned(),
            drafted,
        })
    }

    pub fn subtree_pull_plan(&self, index: usize) -> Result<ManagementPlan, ManagementRefusal> {
        let target = self.subtree_target(index)?;
        Ok(ManagementPlan {
            operation: MutationOperation::PullSubtree {
                request: SubtreePullRequest {
                    prefix: target.prefix,
                    remote_url: target.remote_url,
                    git_ref: target.git_ref,
                    squash: target.drafted && self.option_enabled,
                    configured_remote: None,
                },
            },
            job: copy::JOB_PULLING_SUBTREE,
            failure: copy::SUBTREE_PULL_FAILED,
        })
    }

    pub fn draft_subtree(
        &mut self,
        mode: SubtreeMode,
        index: usize,
    ) -> Result<bool, ManagementRefusal> {
        let entry = self.listed_subtree(index)?;
        let prefix = entry.prefix.clone();
        let draft = SubtreeDraft::Existing { mode, prefix: prefix.clone() };
        if self.subtree_draft.as_ref() == Some(&draft) {
            return Ok(false);
        }
        let remote = entry.remote_hint.clone().filter(|hint| !hint.is_empty());
        self.clear_drafts();
        self.subtree_draft = Some(draft);
        self.drafts[PRIMARY_FIELD] = prefix;
        match remote {
            Some(remote) => {
                self.drafts[SECONDARY_FIELD] = remote;
                self.focus_field(TERTIARY_FIELD);
            }
            None => self.focus_field(SECONDARY_FIELD),
        }
        Ok(true)
    }

    pub fn submit_subtree(&self) -> Result<SubtreeSubmission, ManagementRefusal> {
        match self.subtree_draft.as_ref() {
            Some(SubtreeDraft::Existing { mode, prefix }) => {
                let index = self.subtree_index(prefix)?;
                match mode {
                    SubtreeMode::Pull => {
                        self.subtree_pull_plan(index).map(SubtreeSubmission::Mutate)
                    }
                    SubtreeMode::Push => self.subtree_push_plan(index).map(SubtreeSubmission::Push),
                }
            }
            Some(SubtreeDraft::Add) | None => Err(ManagementRefusal::SubtreeIndex),
        }
    }

    pub fn subtree_index(&self, prefix: &str) -> Result<usize, ManagementRefusal> {
        self.subtrees
            .as_ref()
            .and_then(Listing::listed)
            .and_then(|listing| listing.entries.iter().position(|entry| entry.prefix == prefix))
            .ok_or(ManagementRefusal::SubtreeIndex)
    }

    pub fn subtree_push_plan(&self, index: usize) -> Result<SubtreePushPlan, ManagementRefusal> {
        let target = self.subtree_target(index)?;
        if !target.drafted || self.drafts[TERTIARY_FIELD].trim().is_empty() {
            return Err(ManagementRefusal::PushBranchRequired);
        }
        Ok(RequestPlan {
            request: SubtreePushRequest {
                prefix: target.prefix,
                remote_url: target.remote_url,
                git_ref: target.git_ref,
                configured_remote: None,
            },
            job: copy::JOB_PUSHING_SUBTREE,
            failure: copy::SUBTREE_PUSH_FAILED,
        })
    }

    pub fn add_subtree(&self) -> Result<ManagementPlan, ManagementRefusal> {
        let (Some(prefix), Some(remote_url)) =
            (single_word(&self.drafts[PRIMARY_FIELD]), single_word(&self.drafts[SECONDARY_FIELD]))
        else {
            return Err(ManagementRefusal::SubtreeSpec);
        };
        let git_ref = ref_word(&self.drafts[TERTIARY_FIELD])?;
        let squash = self.option_enabled;
        Ok(ManagementPlan {
            operation: MutationOperation::AddSubtree {
                request: SubtreeAddRequest {
                    prefix: prefix.to_owned(),
                    remote_url: remote_url.to_owned(),
                    git_ref: git_ref.to_owned(),
                    squash,
                    configured_remote: None,
                },
            },
            job: copy::JOB_ADDING_SUBTREE,
            failure: copy::SUBTREE_ADD_FAILED,
        })
    }

    pub fn worktree_listing(&self) -> Option<&[Worktree]> {
        self.worktrees.as_ref()?.listed().map(Vec::as_slice)
    }

    pub fn worktree_listing_state(&self) -> Option<&Listing<Vec<Worktree>>> {
        self.worktrees.as_ref()
    }

    pub fn worktree_leases(&self) -> Option<&Listing<Vec<AgentWorktreeLease>>> {
        self.leases.as_ref()
    }

    pub fn lease_state_confirmed(&self) -> bool {
        self.leases_confirmed()
    }

    pub fn worktree_path(&self, index: usize) -> Option<&str> {
        let worktrees = self.worktrees.as_ref()?.listed()?;
        worktrees.get(index).map(|worktree| worktree.path.as_str())
    }

    pub fn worktree_target(&self, index: usize) -> Option<ContextTarget> {
        ContextTarget::worktree(index, self.worktrees.as_ref()?.listed()?.get(index)?)
    }

    pub fn submodule_workdir(&self, index: usize) -> Option<String> {
        let path = self.submodule_path(index)?;
        let inspection =
            self.inspection.as_ref().filter(|inspected| inspected.entry.path == path)?;
        match &inspection.checkout {
            SubmoduleCheckout::Available { workdir_path, .. } => Some(workdir_path.clone()),
            _ => None,
        }
    }

    pub fn submodule_path(&self, index: usize) -> Option<String> {
        self.submodules.as_ref()?.listed()?.entries.get(index).map(|entry| entry.path.clone())
    }

    pub fn submodules_body(&self) -> ManagementBody {
        match &self.submodules {
            None | Some(Listing::Pending) => ManagementBody::Loading,
            Some(Listing::Unavailable(_)) => ManagementBody::Notice(copy::SUBMODULE_EMPTY),
            Some(Listing::Listed(listing)) => {
                let entries = listing
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| submodule_row(index, entry));
                let issues = listing.issues.iter().map(|issue| ManagementRow {
                    label: copy::SUBMODULE_ISSUE.to_owned(),
                    detail: issue.path.clone().into_iter().collect(),
                    actions: Vec::new(),
                });
                let truncated = listing.truncation.iter().map(|_| ManagementRow {
                    label: copy::SUBMODULE_TRUNCATED.to_owned(),
                    detail: String::new(),
                    actions: Vec::new(),
                });
                let rows: Vec<ManagementRow> = entries.chain(issues).chain(truncated).collect();
                if rows.is_empty() {
                    ManagementBody::Notice(copy::SUBMODULE_EMPTY)
                } else {
                    ManagementBody::Rows(rows)
                }
            }
        }
    }

    pub fn subtrees_body(&self) -> ManagementBody {
        match &self.subtrees {
            None | Some(Listing::Pending) => ManagementBody::Loading,
            Some(Listing::Unavailable(_)) => ManagementBody::Notice(copy::SUBTREE_EMPTY),
            Some(Listing::Listed(listing)) => {
                let entries = listing.entries.iter().enumerate().map(subtree_row);
                if listing.complete {
                    rows_or(entries, copy::SUBTREE_EMPTY)
                } else {
                    ManagementBody::Incomplete(entries.collect())
                }
            }
        }
    }

    fn health_controls_row(&self, report: &BranchHygieneReport) -> ManagementRow {
        let rows = report.health.iter().flat_map(|health| health.rows.iter());
        let eligible = rows.filter(|row| removable_entry(report, row).is_some()).count();
        let selected = self.health.selected.len();
        ManagementRow {
            label: copy::HEALTH_CONTROLS.to_owned(),
            detail: join(
                [
                    copy::health_stale_after(self.health.stale_days),
                    copy::health_eligible(eligible),
                    copy::health_selected(selected),
                ]
                .into_iter()
                .chain((eligible == 0).then(|| copy::HEALTH_NOTHING_TO_CLEAN.to_owned()))
                .chain((eligible == 0).then(|| copy::HEALTH_NOTHING_TO_CLEAN_HINT.to_owned())),
            ),
            actions: [
                Some((
                    ManagementAction::Open(ManagementTab::BranchHealth),
                    copy::MANAGEMENT_REFRESH,
                )),
                (selected > 0)
                    .then_some((ManagementAction::RemoveSelected, copy::HEALTH_REMOVE_SELECTED)),
            ]
            .into_iter()
            .flatten()
            .collect(),
        }
    }

    pub fn body(&self, stashes: &[StashEntry]) -> ManagementBody {
        match self.tab {
            None | Some(ManagementTab::Worktrees) => ManagementBody::Loading,
            Some(ManagementTab::Stashes) => {
                rows_or(stashes.iter().enumerate().map(stash_row), copy::STASH_EMPTY)
            }
            Some(ManagementTab::Submodules) => self.submodules_body(),
            Some(ManagementTab::Subtrees) => self.subtrees_body(),
            Some(ManagementTab::Remotes) => {
                rows_or(self.remotes.iter().enumerate().map(remote_row), copy::REMOTES_EMPTY)
            }
            Some(ManagementTab::TeamDocuments) => ManagementBody::Notice(copy::TEAM_DOCUMENTS_HINT),
            Some(ManagementTab::BranchHealth) => match &self.hygiene {
                None => ManagementBody::Loading,
                Some(report) => match &report.health {
                    None => ManagementBody::Notice(copy::HEALTH_EMPTY),
                    Some(health) => ManagementBody::Health {
                        controls: self.health_controls_row(report),
                        rows: health
                            .rows
                            .iter()
                            .enumerate()
                            .map(|(index, row)| {
                                health_row(index, row, report, &self.health.selected)
                            })
                            .collect(),
                    },
                },
            },
        }
    }
}

fn rows_or(rows: impl Iterator<Item = ManagementRow>, empty: &'static str) -> ManagementBody {
    let rows: Vec<ManagementRow> = rows.collect();
    if rows.is_empty() { ManagementBody::Notice(empty) } else { ManagementBody::Rows(rows) }
}

pub(super) fn single_word(draft: &str) -> Option<&str> {
    let word = draft.trim();
    (!word.is_empty() && !word.contains(char::is_whitespace)).then_some(word)
}

fn ref_word(draft: &str) -> Result<&str, ManagementRefusal> {
    match draft.trim() {
        "" => Ok(SUBTREE_DEFAULT_REF),
        typed => single_word(typed).ok_or(ManagementRefusal::SubtreeSpec),
    }
}

pub(super) fn valid_name(draft: &str) -> Result<&str, ManagementRefusal> {
    let name = draft.trim();
    if name.is_empty() {
        return Err(ManagementRefusal::EmptyName);
    }
    if name.contains(FORBIDDEN_NAME_CHARACTERS) || name.starts_with(HIDDEN_NAME_PREFIX) {
        return Err(ManagementRefusal::InvalidName);
    }
    Ok(name)
}

pub fn stash_label(stash: &StashEntry) -> String {
    copy::stash_label(stash.index, &stash.message)
}

pub fn branch_busy_blocker(error: &Error) -> Option<String> {
    match error {
        Error::WorktreeOccupiedByAgent { .. } => Some(error.to_string()),
        Error::RepositoryLeaseBusy { .. } | Error::RepositoryScopeBusy => {
            Some(copy::HEALTH_BLOCKER_LEASE.to_owned())
        }
        Error::WorktreeLockedByAgent { .. } => Some(copy::HEALTH_BLOCKER_LOCKED.to_owned()),
        _ => None,
    }
}

fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts.into_iter().collect::<Vec<_>>().join(copy::DETAIL_SEPARATOR)
}

pub fn worktree_unavailable_line(reason: WorktreeUnavailableReason) -> &'static str {
    match reason {
        WorktreeUnavailableReason::Missing => copy::WORKTREE_MISSING,
        WorktreeUnavailableReason::PermissionDenied => copy::WORKTREE_DENIED,
        WorktreeUnavailableReason::InvalidRepository => copy::WORKTREE_INVALID,
    }
}

pub fn remove_worktree_plan(worktree: &Worktree) -> ManagementPlan {
    remove_worktree_plan_forced(worktree, WORKTREE_REMOVE_WITHOUT_FORCE)
}

fn remove_worktree_plan_forced(worktree: &Worktree, force: u8) -> ManagementPlan {
    let operation = if worktree.prunable || worktree.unavailable_reason.is_some() {
        MutationOperation::RemoveWorktreeRegistration { worktree_path: worktree.path.clone() }
    } else {
        MutationOperation::RemoveWorktree { worktree_path: worktree.path.clone(), force }
    };
    ManagementPlan {
        operation,
        job: copy::JOB_REMOVING_WORKTREE,
        failure: copy::WORKTREE_REMOVE_FAILED,
    }
}

fn remove_remote_plan(remote: &RemoteEntry) -> ManagementPlan {
    ManagementPlan {
        operation: MutationOperation::RemoveRemote { name: remote.name.clone() },
        job: copy::JOB_REMOVING_REMOTE,
        failure: copy::REMOTE_REMOVE_FAILED,
    }
}

fn remote_row((index, remote): (usize, &RemoteEntry)) -> ManagementRow {
    ManagementRow {
        label: remote.name.clone(),
        detail: remote.sanitized_url.clone(),
        actions: vec![
            (ManagementAction::RenameRemote(index), copy::REMOTE_RENAME),
            (ManagementAction::RemoveRemote(index), copy::ACTION_REMOVE),
        ],
    }
}

pub fn apply_stash_plan(stash: &StashEntry) -> ManagementPlan {
    ManagementPlan {
        operation: MutationOperation::ApplyStash {
            request: StashApplyRequest {
                index: stash.index,
                oid: stash.oid.clone(),
                reinstate_index: false,
            },
        },
        job: copy::JOB_APPLYING_STASH,
        failure: copy::STASH_APPLY_FAILED,
    }
}

pub fn pop_stash_plan(stash: &StashEntry) -> ManagementPlan {
    ManagementPlan {
        operation: MutationOperation::PopStash {
            request: StashPopRequest {
                index: stash.index,
                oid: stash.oid.clone(),
                reinstate_index: false,
            },
        },
        job: copy::JOB_CONTEXT_STASH,
        failure: copy::STASH_POP_FAILED,
    }
}

pub fn drop_stash_plan(stash: &StashEntry) -> ManagementPlan {
    ManagementPlan {
        operation: MutationOperation::DropStash {
            request: StashDropRequest { index: stash.index, oid: stash.oid.clone() },
        },
        job: copy::JOB_DROPPING_STASH,
        failure: copy::STASH_DROP_FAILED,
    }
}

pub(super) fn live_lease_for<'a>(
    leases: Option<&'a Listing<Vec<AgentWorktreeLease>>>,
    worktree: &Worktree,
) -> Option<&'a AgentWorktreeLease> {
    leases?.listed()?.iter().find(|lease| {
        Path::new(&lease.worktree_path).components().eq(Path::new(&worktree.path).components())
            && matches!(lease.status, AgentLeaseStatus::Active | AgentLeaseStatus::Draining)
    })
}

pub(super) fn registration_only(worktree: &Worktree) -> bool {
    worktree.unavailable_reason.is_some() || worktree.prunable
}

pub(super) fn worktree_remove_refusal(
    worktree: &Worktree,
    lease: Option<&AgentWorktreeLease>,
    confirmed: bool,
) -> Option<&'static str> {
    if worktree.is_current {
        Some(copy::WORKTREE_REMOVE_CURRENT)
    } else if worktree.locked {
        Some(copy::WORKTREE_REMOVE_LOCKED)
    } else if lease.is_some() {
        Some(copy::WORKTREE_REMOVE_LEASED)
    } else if !confirmed {
        Some(copy::LEASE_UNCONFIRMED)
    } else {
        None
    }
}

fn stash_row((index, stash): (usize, &StashEntry)) -> ManagementRow {
    ManagementRow {
        label: stash_label(stash),
        detail: stash.branch_name.clone().into_iter().collect(),
        actions: vec![
            (ManagementAction::ApplyStash(index), copy::STASH_APPLY),
            (ManagementAction::PopStash(index), copy::STASH_POP),
            (ManagementAction::DropStash(index), copy::STASH_DROP),
        ],
    }
}

fn presence_line(presence: &SubmodulePresence) -> String {
    match presence {
        SubmodulePresence::Missing => copy::SUBMODULE_MISSING.to_owned(),
        SubmodulePresence::Empty => copy::SUBMODULE_EMPTY_DIRECTORY.to_owned(),
        SubmodulePresence::NotARepository => copy::SUBMODULE_NOT_REPOSITORY.to_owned(),
        SubmodulePresence::Present => copy::SUBMODULE_PRESENT.to_owned(),
        SubmodulePresence::Refused { reason } => refused_line(*reason),
    }
}

fn open_failure_reason(reason: SubmoduleOpenFailure) -> &'static str {
    match reason {
        SubmoduleOpenFailure::NotAGitRepository => copy::SUBMODULE_FAILURE_NOT_REPOSITORY,
        SubmoduleOpenFailure::Bare => copy::SUBMODULE_FAILURE_BARE,
        SubmoduleOpenFailure::HeadUnreadable => copy::SUBMODULE_FAILURE_HEAD,
        SubmoduleOpenFailure::IndexUnreadable => copy::SUBMODULE_FAILURE_INDEX,
    }
}

fn head_oid(head: &SubmoduleHead) -> Option<&str> {
    match head {
        SubmoduleHead::Unborn => None,
        SubmoduleHead::Detached { oid } | SubmoduleHead::Branch { oid, .. } => Some(oid),
    }
}

fn pin_lines(head: &SubmodulePin, index: &SubmoduleIndexPin) -> Vec<String> {
    let head_value = pin_field(copy::SUBMODULE_FIELD_HEAD_PIN, head).value;
    match (head, index) {
        (SubmodulePin::Pinned { oid: head_oid }, SubmoduleIndexPin::Staged { oid })
            if head_oid == oid =>
        {
            vec![field_line(copy::PIN_PINNED, &head_value)]
        }
        (_, SubmoduleIndexPin::Absent | SubmoduleIndexPin::NotGitlink) => {
            vec![field_line(copy::SUBMODULE_FIELD_HEAD_PIN, &head_value)]
        }
        _ => {
            let index_value = index_pin_fields(index).into_iter().next().map(|field| field.value);
            std::iter::once(field_line(copy::SUBMODULE_FIELD_HEAD_PIN, &head_value))
                .chain(index_value.map(|value| field_line(copy::SUBMODULE_FIELD_INDEX_PIN, &value)))
                .collect()
        }
    }
}

fn field_line(label: &str, value: &str) -> String {
    format!("{label} {value}")
}

fn dirty_line(dirty: &SubmoduleDirty) -> String {
    match dirty {
        SubmoduleDirty::Clean => copy::SUBMODULE_CLEAN.to_owned(),
        SubmoduleDirty::Dirty { modified, staged, untracked, .. } => {
            copy::dirty_counts(*modified, *staged, *untracked)
        }
        SubmoduleDirty::Unknown { reason } => copy::dirty_unknown(*reason),
    }
}

fn refused_line(reason: SubmoduleRefusal) -> String {
    copy::submodule_refused(git_engine::submodule_refusal_text(reason))
}

fn checkout_line(checkout: &SubmoduleCheckout) -> String {
    match checkout {
        SubmoduleCheckout::Missing => copy::SUBMODULE_MISSING.to_owned(),
        SubmoduleCheckout::NotARepository => copy::SUBMODULE_NOT_REPOSITORY.to_owned(),
        SubmoduleCheckout::Refused { reason } => refused_line(*reason),
        SubmoduleCheckout::Unreadable { reason } => copy::submodule_state_with_reason(
            copy::SUBMODULE_UNREADABLE,
            open_failure_reason(*reason),
        ),
        SubmoduleCheckout::Available { .. } => copy::SUBMODULE_AVAILABLE.to_owned(),
    }
}

fn submodule_row(index: usize, entry: &SubmoduleEntry) -> ManagementRow {
    let name = match &entry.metadata {
        SubmoduleMetadata::Configured { name, .. } => name.clone(),
        SubmoduleMetadata::Undeclared => copy::SUBMODULE_UNDECLARED.to_owned(),
    };
    ManagementRow {
        label: entry.path.clone(),
        detail: join(
            Some(name)
                .filter(|name| *name != entry.path)
                .into_iter()
                .chain([presence_line(&entry.presence)])
                .chain(pin_lines(&entry.head_pin, &entry.index_pin)),
        ),
        actions: vec![(ManagementAction::InspectSubmodule(index), copy::SUBMODULE_INSPECT)],
    }
}

fn plain_field(label: &'static str, text: impl Into<String>) -> InspectorField {
    InspectorField { label, value: text.into(), copy: None }
}

fn oid_field(label: &'static str, value: String, oid: &str) -> InspectorField {
    InspectorField { label, value, copy: Some(oid.to_owned()) }
}

fn pin_field(label: &'static str, pin: &SubmodulePin) -> InspectorField {
    match pin {
        SubmodulePin::Pinned { oid } => oid_field(label, short_oid(oid), oid),
        SubmodulePin::Absent | SubmodulePin::Unborn => plain_field(label, copy::PIN_ABSENT),
        SubmodulePin::NotGitlink => plain_field(label, copy::PIN_NOT_GITLINK),
        SubmodulePin::Unavailable => plain_field(label, copy::PIN_UNAVAILABLE),
    }
}

fn stage_field(label: &'static str, stage: Option<&str>) -> InspectorField {
    match stage {
        Some(oid) => oid_field(label, short_oid(oid), oid),
        None => plain_field(label, copy::SUBMODULE_NO_STAGE),
    }
}

fn index_pin_fields(pin: &SubmoduleIndexPin) -> Vec<InspectorField> {
    let label = copy::SUBMODULE_FIELD_INDEX_PIN;
    match pin {
        SubmoduleIndexPin::Staged { oid } => vec![oid_field(label, short_oid(oid), oid)],
        SubmoduleIndexPin::Absent => vec![plain_field(label, copy::PIN_ABSENT)],
        SubmoduleIndexPin::NotGitlink => vec![plain_field(label, copy::PIN_NOT_GITLINK)],
        SubmoduleIndexPin::Unavailable => vec![plain_field(label, copy::PIN_UNAVAILABLE)],
        SubmoduleIndexPin::Conflicted { base, ours, theirs } => vec![
            plain_field(label, copy::PIN_CONFLICTED),
            stage_field(copy::SUBMODULE_FIELD_BASE, base.as_deref()),
            stage_field(copy::SUBMODULE_FIELD_OURS, ours.as_deref()),
            stage_field(copy::SUBMODULE_FIELD_THEIRS, theirs.as_deref()),
        ],
    }
}

fn scheme_line(scheme: SubmoduleUrlScheme) -> &'static str {
    match scheme {
        SubmoduleUrlScheme::Https => copy::SUBMODULE_SCHEME_HTTPS,
        SubmoduleUrlScheme::Http => copy::SUBMODULE_SCHEME_HTTP,
        SubmoduleUrlScheme::Ssh => copy::SUBMODULE_SCHEME_SSH,
        SubmoduleUrlScheme::Git => copy::SUBMODULE_SCHEME_GIT,
        SubmoduleUrlScheme::ScpLike => copy::SUBMODULE_SCHEME_SCP,
        SubmoduleUrlScheme::File => copy::SUBMODULE_SCHEME_FILE,
        SubmoduleUrlScheme::Relative => copy::SUBMODULE_SCHEME_RELATIVE,
    }
}

fn url_field(metadata: &SubmoduleMetadata) -> InspectorField {
    let label = copy::SUBMODULE_FIELD_URL;
    match metadata {
        SubmoduleMetadata::Configured { url: Some(url), .. } => plain_field(
            label,
            join(
                [url.display.clone(), scheme_line(url.scheme).to_owned()]
                    .into_iter()
                    .chain(url.redacted.then(|| copy::SUBMODULE_URL_SANITISED.to_owned())),
            ),
        ),
        SubmoduleMetadata::Configured { url: None, .. } | SubmoduleMetadata::Undeclared => {
            plain_field(label, copy::SUBMODULE_NO_URL)
        }
    }
}

fn answer_field(label: &'static str, answer: Option<bool>) -> InspectorField {
    plain_field(
        label,
        match answer {
            Some(true) => copy::SUBMODULE_ANSWER_YES,
            Some(false) => copy::SUBMODULE_ANSWER_NO,
            None => copy::HEALTH_UNKNOWN,
        },
    )
}

fn child_head_field(head: &SubmoduleHead) -> InspectorField {
    let label = copy::SUBMODULE_FIELD_CHILD_HEAD;
    match head {
        SubmoduleHead::Unborn => plain_field(label, copy::SUBMODULE_UNBORN_HEAD),
        SubmoduleHead::Detached { oid } => oid_field(label, short_oid(oid), oid),
        SubmoduleHead::Branch { name, oid } => {
            oid_field(label, format!("{name} {}", short_oid(oid)), oid)
        }
    }
}

fn checkout_fields(checkout: &SubmoduleCheckout) -> Vec<InspectorField> {
    let state = plain_field(copy::SUBMODULE_FIELD_CHECKOUT, checkout_line(checkout));
    match checkout {
        SubmoduleCheckout::Available {
            workdir_path,
            head,
            dirty,
            matches_head_pin,
            matches_index_pin,
        } => vec![
            state,
            plain_field(copy::SUBMODULE_FIELD_WORKDIR, workdir_path.clone()),
            child_head_field(head),
            answer_field(copy::SUBMODULE_FIELD_MATCHES_HEAD, *matches_head_pin),
            answer_field(copy::SUBMODULE_FIELD_MATCHES_INDEX, *matches_index_pin),
            plain_field(copy::SUBMODULE_FIELD_DIRTY, dirty_line(dirty)),
        ],
        SubmoduleCheckout::Missing
        | SubmoduleCheckout::NotARepository
        | SubmoduleCheckout::Refused { .. }
        | SubmoduleCheckout::Unreadable { .. } => vec![state],
    }
}

fn inspector_actions(
    index: usize,
    entry: &SubmoduleEntry,
    checkout: &SubmoduleCheckout,
) -> Vec<(ManagementAction, &'static str)> {
    let (uninitialised, present, removable) = match entry.presence {
        SubmodulePresence::Missing | SubmodulePresence::Empty => (true, false, true),
        SubmodulePresence::Present => (false, true, true),
        SubmodulePresence::NotARepository | SubmodulePresence::Refused { .. } => {
            (false, false, false)
        }
    };
    let openable = matches!(checkout, SubmoduleCheckout::Available { .. });
    [
        uninitialised.then_some((ManagementAction::InitSubmodule(index), copy::SUBMODULE_INIT)),
        present.then_some((ManagementAction::SyncSubmoduleUrl(index), copy::SUBMODULE_SYNC_URL)),
        present.then_some((ManagementAction::UpdateSubmodule(index), copy::SUBMODULE_UPDATE)),
        removable.then_some((ManagementAction::RemoveSubmodule(index), copy::ACTION_REMOVE)),
        openable.then_some((ManagementAction::OpenSubmodule(index), copy::SUBMODULE_OPEN)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn inspector_fields(entry: &SubmoduleEntry, checkout: &SubmoduleCheckout) -> Vec<InspectorField> {
    [url_field(&entry.metadata), pin_field(copy::SUBMODULE_FIELD_HEAD_PIN, &entry.head_pin)]
        .into_iter()
        .chain(index_pin_fields(&entry.index_pin))
        .chain([plain_field(copy::SUBMODULE_FIELD_PRESENCE, presence_line(&entry.presence))])
        .chain(checkout_fields(checkout))
        .collect()
}

fn inspector_view(
    index: usize,
    entry: &SubmoduleEntry,
    checkout: &SubmoduleCheckout,
) -> SubmoduleInspectorView {
    let subtitle = match &entry.metadata {
        SubmoduleMetadata::Configured { name, .. } => copy::declared_name(name),
        SubmoduleMetadata::Undeclared => copy::SUBMODULE_UNDECLARED.to_owned(),
    };
    SubmoduleInspectorView {
        path: entry.path.clone(),
        subtitle,
        fields: inspector_fields(entry, checkout),
        actions: inspector_actions(index, entry, checkout),
        head_pin: match &entry.head_pin {
            SubmodulePin::Pinned { oid } => Some(oid.clone()),
            _ => None,
        },
        index_pin: match &entry.index_pin {
            SubmoduleIndexPin::Staged { oid } => Some(oid.clone()),
            _ => None,
        },
        checked_out: match checkout {
            SubmoduleCheckout::Available { head, .. } => head_oid(head).map(str::to_owned),
            _ => None,
        },
        unavailable: match checkout {
            SubmoduleCheckout::Available { .. } => None,
            _ => Some(checkout_line(checkout)),
        },
        checkout_index: index,
    }
}

fn subtree_row((index, entry): (usize, &SubtreeEntry)) -> ManagementRow {
    let split = match &entry.split_commit {
        Some(oid) => short_oid(oid),
        None => copy::SUBTREE_NONE.to_owned(),
    };
    let copy_split = entry
        .split_commit
        .as_ref()
        .map(|_| (ManagementAction::CopySubtreeSplit(index), copy::SUBTREE_COPY_SPLIT));
    let copy_last_sync =
        (ManagementAction::CopySubtreeLastSync(index), copy::SUBTREE_COPY_LAST_SYNC);
    ManagementRow {
        label: entry.prefix.clone(),
        detail: join([
            format!("{} {split}", copy::SUBTREE_SPLIT),
            format!("{} {}", copy::SUBTREE_LAST_SYNC, short_oid(&entry.last_sync_commit)),
        ]),
        actions: [
            Some((ManagementAction::PullSubtree(index), copy::SUBTREE_PULL)),
            Some((ManagementAction::PushSubtree(index), copy::SUBTREE_PUSH)),
            copy_split,
            Some(copy_last_sync),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn local_branches(branches: &[BranchRef]) -> impl Iterator<Item = &BranchRef> {
    branches.iter().filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
}

fn reason_line(reason: BranchHealthReason) -> &'static str {
    match reason {
        BranchHealthReason::Unknown => copy::HEALTH_UNKNOWN,
        BranchHealthReason::Merged => copy::HEALTH_MERGED,
        BranchHealthReason::Stale => copy::HEALTH_STALE,
        BranchHealthReason::Diverged => copy::HEALTH_DIVERGED,
        BranchHealthReason::Current => copy::HEALTH_CURRENT,
    }
}

fn removable_entry<'a>(
    report: &'a BranchHygieneReport,
    row: &BranchHealthRow,
) -> Option<&'a BranchHygieneEntry> {
    if row.protected {
        return None;
    }
    report.entries.iter().find(|entry| {
        entry.branch_name == row.branch_name
            && !entry.is_head
            && entry.tip_oid.is_some()
            && entry.worktree.is_none()
            && entry.worktrees.is_empty()
            && entry.worktree_path.is_none()
            && entry.worktree_paths.is_empty()
            && !is_base(report, &entry.branch_name)
            && safe_verdict(&entry.verdict)
    })
}

fn is_base(report: &BranchHygieneReport, branch_name: &str) -> bool {
    report.base_ref_name.strip_prefix(LOCAL_BRANCH_PREFIX) == Some(branch_name)
}

fn safe_verdict(verdict: &BranchHygieneVerdict) -> bool {
    match verdict {
        BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. } => true,
        BranchHygieneVerdict::Gone { content, unique_content, .. } => {
            unique_content.is_none() && matches!(content, BranchContentVerdict::Landed { .. })
        }
        BranchHygieneVerdict::Fresh
        | BranchHygieneVerdict::Diverged { .. }
        | BranchHygieneVerdict::Unclassified { .. } => false,
    }
}

fn removal_operation(
    report: &BranchHygieneReport,
    entry: &BranchHygieneEntry,
) -> Option<MutationOperation> {
    Some(MutationOperation::RemoveBranchAndWorktree {
        base_ref: report.base_ref.clone(),
        request: BranchRemovalRequest {
            branch_name: entry.branch_name.clone(),
            observed_tip_oid: entry.tip_oid.clone()?,
            observed_verdict: entry.verdict.clone(),
        },
    })
}

fn number_or_unknown(value: Option<impl ToString>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => copy::UNKNOWN_VALUE.to_owned(),
    }
}

fn health_row(
    index: usize,
    row: &BranchHealthRow,
    report: &BranchHygieneReport,
    selected: &BTreeSet<String>,
) -> HealthTableRow {
    let age = match row.age_days {
        Some(days) => copy::age_days(days),
        None => copy::UNKNOWN_VALUE.to_owned(),
    };
    let removable = removable_entry(report, row).is_some();
    let chosen = selected.contains(&row.branch_name);
    HealthTableRow {
        label: if chosen {
            copy::marked(copy::MARK_DONE, &row.branch_name)
        } else {
            row.branch_name.clone()
        },
        status: join(
            [reason_line(row.reason).to_owned()]
                .into_iter()
                .chain(row.protected.then(|| copy::HEALTH_PROTECTED.to_owned())),
        ),
        age,
        ahead: number_or_unknown(row.ahead),
        behind: number_or_unknown(row.behind),
        debt: number_or_unknown(row.debt),
        actions: [
            removable.then_some((
                ManagementAction::ToggleHealthSelection(index),
                if chosen { copy::HEALTH_DESELECT } else { copy::HEALTH_SELECT },
            )),
            row.tip_oid
                .is_some()
                .then_some((ManagementAction::OpenHealthGraph(index), copy::HEALTH_OPEN_GRAPH)),
            removable.then_some((ManagementAction::RemoveBranch(index), copy::HEALTH_REMOVE)),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}
