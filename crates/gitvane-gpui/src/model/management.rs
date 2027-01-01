use super::WriteAction;
use crate::symbols;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Pixels, Point};
use shared_errors::Error;
use shared_types::settings_schema::SettingScope;
use shared_types::{
    AgentLeaseStatus, AgentWorktreeLease, BranchContentVerdict, BranchCreateRequest,
    BranchHealthReason, BranchHealthRow, BranchHygieneEntry, BranchHygieneReport,
    BranchHygieneVerdict, BranchRef, BranchRemovalRequest, DestructiveOperation, RefKind,
    RemoteEntry, StashApplyRequest, StashDropRequest, StashEntry, StashPopRequest,
    StashSaveRequest, SubmoduleAddRequest, SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry,
    SubmoduleHead, SubmoduleIndexPin, SubmoduleInspection, SubmoduleListing, SubmoduleMetadata,
    SubmoduleOpenFailure, SubmodulePin, SubmodulePresence, SubmoduleRefusal, SubmoduleUrlScheme,
    SubtreeAddRequest, SubtreeEntry, SubtreeListing, SubtreePullRequest, SubtreePushRequest,
    Worktree, WorktreeRemoveWithBranchRequest, WorktreeUnavailableReason, is_relative_address,
    resolve_address, resolve_recorded,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::team_document_sync::TeamDocumentSyncRequest;
use workspace_runtime::team_identity::RebindPlan;
use workspace_runtime::transport::TransportOperation;

use super::Listing;
use super::consequence::{ConsequenceRead, ConsequenceView};
use super::context_menu::ContextTarget;
use super::form_focus::FieldFocus;
use super::rebase::short_oid;
use super::repository::stash_row_label;
use super::submodule_history::{SubmoduleHistory, SubmodulePage};
use crate::copy;
use crate::messages::escape_control;
use crate::model::{AgentFolders, TerminalFolder};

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

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ManagementTab {
        Worktrees => (copy::COMMON_WORKTREES.as_str(), "worktrees"),
        Stashes => (copy::COMMON_STASHES.as_str(), "stashes"),
        Submodules => (copy::COMMON_SUBMODULES.as_str(), "submodules"),
        Subtrees => (copy::COMMON_SUBTREES.as_str(), "subtrees"),
        BranchHealth => (copy::MANAGE_BRANCH_HEALTH.as_str(), "branch-health"),
        Remotes => (copy::COMMON_REMOTES.as_str(), "remotes"),
        TeamDocuments => (copy::MANAGE_TEAM_DOCUMENTS.as_str(), "team-documents"),
    }
    label: &'static str = 0;
    slug: &'static str = 1;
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

    pub fn input(self) -> Option<ManagementInput> {
        let (fields, option, submit_label, submit) = match self {
            Self::Stashes => (
                STASH_FIELDS,
                Some(copy::STASH_INCLUDE_UNTRACKED.as_str()),
                copy::ACTION_STASH_CHANGES.as_str(),
                ManagementAction::SaveStash,
            ),
            Self::TeamDocuments => (
                TEAM_DOCUMENT_FIELDS,
                Some(copy::TEAM_DOCUMENT_TAKE_OWNERSHIP.as_str()),
                copy::TEAM_DOCUMENT_SYNC.as_str(),
                ManagementAction::SyncTeamDocument,
            ),
            Self::Subtrees => (
                SUBTREE_FIELDS,
                Some(copy::SUBTREE_SQUASH.as_str()),
                copy::ACTION_ADD_SUBTREE.as_str(),
                ManagementAction::AddSubtree,
            ),
            Self::BranchHealth => (
                HEALTH_FIELDS,
                None,
                copy::HEALTH_DAYS_APPLY.as_str(),
                ManagementAction::SetStaleDays,
            ),
            Self::Worktrees | Self::Submodules | Self::Remotes => return None,
        };
        let secondary =
            if self == Self::TeamDocuments { TEAM_DOCUMENT_ACTIONS } else { Default::default() };
        Some(ManagementInput { fields, option_label: option, submit_label, submit, secondary })
    }
}

const fn field(label: ::texts::Text, placeholder: ::texts::Caption) -> ManagementField {
    ManagementField { label, placeholder }
}

const STASH_FIELDS: &[ManagementField] =
    &[field(copy::FIELD_MESSAGE, ::texts::Caption::Key(copy::STASH_MESSAGE_PLACEHOLDER))];
const REMOTE_FIELDS: &[ManagementField] = &[
    field(copy::COMMON_NAME, ::texts::Caption::Key(copy::REMOTE_NAME_PLACEHOLDER)),
    field(copy::COMMON_URL, ::texts::Caption::Plain(symbols::REMOTE_URL_PLACEHOLDER)),
];
const TEAM_DOCUMENT_ACTIONS: &[(::texts::Text, ManagementAction)] = &[
    (copy::TEAM_DOCUMENT_REBIND, ManagementAction::RebindTeamDocument),
    (copy::TEAM_DOCUMENT_CREATE, ManagementAction::CreateTeamDocument),
];
const TEAM_DOCUMENT_FIELDS: &[ManagementField] = &[
    field(copy::FIELD_DOCUMENT, ::texts::Caption::Key(copy::TEAM_DOCUMENT_PLACEHOLDER)),
    field(copy::COMMON_REMOTE, ::texts::Caption::Key(copy::REMOTE_NAME_PLACEHOLDER)),
];
const SUBTREE_FIELDS: &[ManagementField] = &[
    field(copy::FIELD_PREFIX, ::texts::Caption::Plain(symbols::SUBTREE_PREFIX_PLACEHOLDER)),
    field(copy::COMMON_REPOSITORY, ::texts::Caption::Plain(symbols::REMOTE_URL_PLACEHOLDER)),
    field(copy::FIELD_REF, ::texts::Caption::Key(copy::COMMON_HEAD_2)),
];
const HEALTH_FIELDS: &[ManagementField] =
    &[field(copy::FIELD_STALE_DAYS, ::texts::Caption::Key(copy::HEALTH_DAYS_PLACEHOLDER))];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagementField {
    pub label: ::texts::Text,
    pub placeholder: ::texts::Caption,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagementInput {
    pub fields: &'static [ManagementField],
    pub option_label: Option<&'static str>,
    pub submit_label: &'static str,
    pub submit: ManagementAction,
    pub secondary: &'static [(::texts::Text, ManagementAction)],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagementAction {
    Open(ManagementTab),
    Close,
    ToggleOption,
    SaveStash,
    CreateBranch,
    OpenRemoteAdd,
    SubmitRemote,
    SyncTeamDocument,
    CreateTeamDocument,
    RebindTeamDocument,
    EditRemote(usize),
    RemoveRemote(usize),
    ToggleFetchByHand(usize),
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
    OpenSubmoduleAdd,
    OpenSubmoduleAddress(usize),
    SubmitSubmoduleForm,
    CloseForm,
    Confirm,
    Cancel,
}

impl ManagementAction {
    pub fn write_action(&self) -> Option<WriteAction> {
        match self {
            Self::SaveStash | Self::ApplyStash(_) | Self::PopStash(_) | Self::DropStash(_) => {
                Some(WriteAction::Stash)
            }
            Self::CreateBranch => Some(WriteAction::Branch),
            Self::OpenRemoteAdd
            | Self::SubmitRemote
            | Self::EditRemote(_)
            | Self::RemoveRemote(_) => Some(WriteAction::Remote),
            Self::CreateTeamDocument | Self::RebindTeamDocument => Some(WriteAction::TeamDocument),
            Self::RemoveBranch(_)
            | Self::RemoveSelected
            | Self::ForceRemoveWorktree(_)
            | Self::RemoveWorktreeWithBranch(_)
            | Self::PruneWorktrees => Some(WriteAction::Worktree),
            Self::RemoveWorktree(_) => Some(WriteAction::Workspace),
            Self::InitSubmodule(_)
            | Self::SyncSubmoduleUrl(_)
            | Self::UpdateSubmodule(_)
            | Self::RemoveSubmodule(_)
            | Self::CheckoutSubmoduleCommit(_)
            | Self::PullSubtree(_)
            | Self::PushSubtree(_)
            | Self::SubmitSubtree
            | Self::AddSubtree
            | Self::ToggleSubtreeForm
            | Self::OpenSubmoduleAdd
            | Self::OpenSubmoduleAddress(_)
            | Self::SubmitSubmoduleForm => Some(WriteAction::Submodule),
            _ => None,
        }
    }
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
    pub label: ::texts::Text,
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
    Existing { mode: SubtreeMode, prefix: String, prefilled: Option<String> },
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ManagementRefusal {
        EmptyName => (copy::COMMON_ENTER_A_NAME_FIRST,),
        InvalidName => (copy::REFUSAL_NAME_INVALID,),
        NoParent => (copy::REFUSAL_NO_PARENT,),
        NoSubtreeRemote => (copy::REFUSAL_NO_SUBTREE_REMOTE,),
        SubtreeIndex => (copy::REFUSAL_SUBTREE_INDEX,),
        NoSplitCommit => (copy::REFUSAL_NO_SPLIT_COMMIT,),
        SubtreeSpec => (copy::REFUSAL_SUBTREE_SPEC,),
        SubmoduleSpec => (copy::REFUSAL_SUBMODULE_SPEC,),
        SubmoduleAddress => (copy::REFUSAL_SUBMODULE_ADDRESS,),
        TeamDocumentSpec => (copy::REFUSAL_TEAM_DOCUMENT_SPEC,),
        PushBranchRequired => (copy::REFUSAL_SUBTREE_PUSH_BRANCH,),
        RemoteSpec => (copy::REFUSAL_REMOTE_SPEC,),
        RemoteName => (copy::REFUSAL_REMOTE_NAME,),
        StaleDays => (copy::REFUSAL_STALE_DAYS,),
        NoRemovableSelection => (copy::REFUSAL_NO_REMOVABLE_SELECTION,),
    }
    line: ::texts::Text = 0;
}

#[derive(Debug, Clone)]
pub struct ConsequenceRequest {
    pub operation: DestructiveOperation,
    pub subject: String,
    pub generation: u64,
}

#[derive(Debug, Clone)]
struct TrackedConsequence {
    subject: String,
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
            title: copy::ENGINE_REVOKE_TITLE.as_str(),
            warning: copy::ENGINE_REVOKE_WARNING.as_str(),
            confirm: copy::ENGINE_REVOKE_CONFIRM.as_str(),
            subject: destination,
        }
    }

    pub fn revoke_ai_help_consent(subject: String) -> Self {
        Self {
            title: copy::AI_HELP_REVOKE_TITLE.as_str(),
            warning: copy::AI_HELP_REVOKE_WARNING.as_str(),
            confirm: copy::AI_HELP_REVOKE_CONFIRM.as_str(),
            subject,
        }
    }

    pub fn revoke_companion(name: String) -> Self {
        Self {
            title: copy::COMPANION_REMOVE_TITLE.as_str(),
            warning: copy::COMPANION_REMOVE_WARNING.as_str(),
            confirm: copy::COMPANION_REMOVE.as_str(),
            subject: name,
        }
    }

    pub fn remove_tracker(label: String) -> Self {
        Self {
            title: copy::REPO_SETTINGS_REMOVE_TRACKER_TITLE.as_str(),
            warning: copy::REPO_SETTINGS_REMOVE_TRACKER_WARNING.as_str(),
            confirm: copy::COMMON_DISCONNECT.as_str(),
            subject: label,
        }
    }

    pub fn trust_folder(subject: String) -> Self {
        Self {
            title: copy::TRUST_FOLDER_TITLE.as_str(),
            warning: copy::TRUST_FOLDER_WARNING.as_str(),
            confirm: copy::TRUST_FOLDER_CONFIRM.as_str(),
            subject,
        }
    }

    pub fn start_default_settings(scope: SettingScope, kept: String) -> Self {
        Self {
            title: copy::SETTINGS_START_DEFAULTS_TITLE.as_str(),
            warning: match scope {
                SettingScope::Global => copy::SETTINGS_START_DEFAULTS_WARNING.as_str(),
                SettingScope::Repository => {
                    copy::SETTINGS_START_REPOSITORY_DEFAULTS_WARNING.as_str()
                }
            },
            confirm: copy::SETTINGS_START_DEFAULTS.as_str(),
            subject: kept,
        }
    }

    pub fn agents_on_this_computer() -> Self {
        Self {
            title: copy::AGENT_ACCESS_ASK_TITLE.as_str(),
            warning: copy::AGENT_ACCESS_ON_THIS_COMPUTER_WARNING.as_str(),
            confirm: copy::COMMON_ALLOW.as_str(),
            subject: copy::COMMON_ON_THIS_COMPUTER.to_owned(),
        }
    }

    pub fn check_own_reviews(cost: String) -> Self {
        Self {
            title: copy::REVIEW_OWN_ASK_TITLE.as_str(),
            warning: copy::REVIEW_OWN_ASK_WARNING.as_str(),
            confirm: copy::COMMON_TURN_ON.as_str(),
            subject: cost,
        }
    }

    pub fn share_weekly_totals(label: &str) -> Self {
        Self {
            title: copy::SHARE_TOTALS_ASK_TITLE.as_str(),
            warning: copy::SHARE_TOTALS_ASK_WARNING.as_str(),
            confirm: copy::SHARE_TOTALS_ASK_CONFIRM.as_str(),
            subject: label.to_owned(),
        }
    }

    pub fn stop_active_agent_runs(count: usize) -> Self {
        Self {
            title: copy::AGENT_ACCESS_STOP_ACTIVE_RUNS_TITLE.as_str(),
            warning: copy::AGENT_ACCESS_STOP_ACTIVE_RUNS_WARNING.as_str(),
            confirm: copy::AGENT_ACCESS_STOP_ACTIVE_RUNS_CONFIRM.as_str(),
            subject: copy::agent_access_active_run_count(count),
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
                paths: Vec::new(),
            },
        },
        job: copy::JOB_SAVING_STASH,
        failure: copy::STASH_SAVE_FAILED,
    }
}

#[derive(Debug, Clone)]
pub struct ManagementPlan {
    pub operation: MutationOperation,
    pub job: ::texts::Text,
    pub failure: ::texts::Text,
}

#[derive(Debug, Clone)]
pub struct RequestPlan<R> {
    pub request: R,
    pub job: ::texts::Text,
    pub failure: ::texts::Text,
}

pub type TeamDocumentSyncPlan = RequestPlan<TeamDocumentSyncRequest>;
pub type TeamDocumentNamePlan = RequestPlan<String>;
pub type SubtreePushPlan = RequestPlan<SubtreePushRequest>;
pub type SubtreeFetchPlan = RequestPlan<TransportOperation>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmoduleForm {
    Add,
    Address { path: String },
}

#[derive(Debug, Clone)]
pub enum SubmoduleSubmission {
    Add(SubtreeFetchPlan),
    Address(ManagementPlan),
}

#[derive(Debug, Clone)]
pub enum SubtreeSubmission {
    Fetch(SubtreeFetchPlan),
    Push(SubtreePushPlan),
}

#[derive(Debug, Clone)]
pub struct ManagementBatch {
    pub operations: Vec<MutationOperation>,
    pub skip_labels: Vec<String>,
    pub job: ::texts::Text,
    pub failure: ::texts::Text,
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
    typed: bool,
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
    DropStash,
    RemoveBranch,
    RemoveSelectedBranches,
    RemoveSubmodule,
    CheckoutSubmoduleCommit,
    RemoveRemote,
    RebindTeamDocuments,
    SubtreeAddress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteForm {
    Add,
    Edit { name: String, url: String },
}

#[derive(Debug, Default)]
pub struct ManagementModel {
    remote_form: Option<RemoteForm>,
    terminal_folders: Vec<TerminalFolder>,
    agent_folders: AgentFolders,
    rebind: Option<RebindPlan>,
    subtree_address: Option<(SubtreeFetchPlan, String)>,
    tab: Option<ManagementTab>,
    drafts: [String; MANAGEMENT_FIELD_COUNT],
    stash_message: String,
    focus: FieldFocus<usize>,
    option_enabled: bool,
    branch_form: Option<String>,
    subtree_draft: Option<SubtreeDraft>,
    submodule_form: Option<SubmoduleForm>,
    worktrees: Option<Listing<Vec<Worktree>>>,
    workspaces: bool,
    leases: Option<Listing<Vec<AgentWorktreeLease>>>,
    leases_reading: bool,
    bisecting: HashSet<String>,
    submodules: Option<Listing<SubmoduleListing>>,
    inspection: Option<SubmoduleInspection>,
    pub history: SubmoduleHistory,
    subtrees: Option<Listing<SubtreeListing>>,
    hygiene: Option<BranchHygieneReport>,
    health: HealthControls,
    remotes: Vec<RemoteEntry>,
    fetch_by_hand: Option<BTreeSet<String>>,
    pending: Option<Pending>,
    pending_subject: Option<String>,
    consequence: Option<TrackedConsequence>,
    consequence_generation: u64,
}

impl ManagementModel {
    pub fn tab(&self) -> Option<ManagementTab> {
        self.tab
    }

    fn park_stash_message(&mut self) {
        if self.tab == Some(ManagementTab::Stashes) {
            self.stash_message = std::mem::take(&mut self.drafts[PRIMARY_FIELD]);
        }
    }

    pub fn open(&mut self, tab: ManagementTab) {
        self.park_stash_message();
        self.tab = Some(tab);
        self.clear_drafts();
        if tab == ManagementTab::Stashes {
            self.drafts[PRIMARY_FIELD] = std::mem::take(&mut self.stash_message);
        }
        self.pending = None;
        self.consequence = None;
        self.health.base_menu = None;
        match tab {
            ManagementTab::Submodules => self.inspection = None,
            ManagementTab::Worktrees => self.leases = None,
            _ => {}
        }
    }

    pub fn close(&mut self) {
        self.park_stash_message();
        *self = Self {
            stash_message: std::mem::take(&mut self.stash_message),
            remotes: std::mem::take(&mut self.remotes),
            consequence_generation: self.consequence_generation,
            worktrees: self.worktrees.take(),
            workspaces: self.workspaces,
            leases: self.leases.take(),
            leases_reading: self.leases_reading,
            bisecting: std::mem::take(&mut self.bisecting),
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

    pub fn set_workspaces(&mut self, workspaces: bool) {
        self.workspaces = workspaces;
    }

    pub fn set_remotes(&mut self, remotes: Vec<RemoteEntry>) {
        self.remotes = remotes;
    }

    pub fn set_fetch_by_hand(&mut self, by_hand: Option<BTreeSet<String>>) {
        self.fetch_by_hand = by_hand;
    }

    pub fn remote_name(&self, index: usize) -> Option<String> {
        self.remotes.get(index).map(|remote| remote.name.clone())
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
        self.submodule_form = None;
        self.remote_form = None;
    }

    pub fn form_open(&self) -> bool {
        self.remote_form.is_some() || self.subtree_draft.is_some()
    }

    pub fn dialog_input(&self) -> Option<ManagementInput> {
        let remote = |submit_label| ManagementInput {
            fields: REMOTE_FIELDS,
            option_label: None,
            submit_label,
            submit: ManagementAction::SubmitRemote,
            secondary: &[],
        };
        match &self.remote_form {
            Some(RemoteForm::Add) => Some(remote(copy::REMOTE_ADD.as_str())),
            Some(RemoteForm::Edit { .. }) => Some(remote(copy::REMOTE_SAVE.as_str())),
            None => self.subtree_input(),
        }
    }

    pub fn dialog_title(&self) -> Option<&'static str> {
        match &self.remote_form {
            Some(RemoteForm::Edit { .. }) => Some(copy::COMMON_EDIT_REMOTE.as_str()),
            _ => self.dialog_input().map(|input| input.submit_label),
        }
    }

    pub fn open_remote_add(&mut self) {
        self.clear_drafts();
        self.remote_form = Some(RemoteForm::Add);
    }

    pub fn edit_remote(&mut self, index: usize) -> Result<(), ManagementRefusal> {
        let remote = self.remotes.get(index).ok_or(ManagementRefusal::RemoteName)?;
        let (name, url) = (remote.name.clone(), remote.sanitized_url.clone());
        self.clear_drafts();
        self.drafts[PRIMARY_FIELD] = name.clone();
        self.drafts[SECONDARY_FIELD] = url.clone();
        self.remote_form = Some(RemoteForm::Edit { name, url });
        Ok(())
    }

    pub fn submit_remote(&self) -> Result<ManagementBatch, ManagementRefusal> {
        let Some(RemoteForm::Edit { name, url }) = &self.remote_form else {
            return self.add_remote().map(ManagementBatch::from);
        };
        let (Some(new_name), Some(new_url)) =
            (single_word(&self.drafts[PRIMARY_FIELD]), single_word(&self.drafts[SECONDARY_FIELD]))
        else {
            return Err(ManagementRefusal::RemoteSpec);
        };
        let address = (new_url != url).then(|| MutationOperation::SetRemoteUrl {
            name: name.clone(),
            url: new_url.to_owned(),
        });
        let rename = (new_name != name).then(|| MutationOperation::RenameRemote {
            old_name: name.clone(),
            new_name: new_name.to_owned(),
        });
        Ok(ManagementBatch {
            operations: address.into_iter().chain(rename).collect(),
            skip_labels: Vec::new(),
            job: copy::JOB_SAVING_REMOTE,
            failure: copy::REMOTE_SAVE_FAILED,
        })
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
                submit_label: copy::SUBTREE_PUSH.as_str(),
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

    pub fn set_bisecting(&mut self, bisecting: HashSet<String>) {
        self.bisecting = bisecting;
    }

    pub fn bisecting_paths(&self) -> &HashSet<String> {
        &self.bisecting
    }

    pub fn set_submodules(&mut self, listing: Listing<SubmoduleListing>) -> Option<usize> {
        self.submodules = Some(listing);
        if self.pending == Some(Pending::RemoveSubmodule) && self.pending_submodule().is_none() {
            self.cancel();
        }
        let inspected = self.inspection.as_ref()?;
        let live = self.submodules.as_ref().and_then(Listing::listed).and_then(|listing| {
            listing.entries.iter().position(|entry| entry.path == inspected.entry.path)
        });
        let Some(index) = live else {
            self.close_inspection();
            return None;
        };
        let current = self.submodule_entry(index)?;
        if *current == inspected.entry {
            return None;
        }
        if self.pending == Some(Pending::CheckoutSubmoduleCommit) {
            self.cancel();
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
        let inspected = self.inspection.take().map(|inspection| inspection.entry.path);
        self.history = SubmoduleHistory::default();
        let orphaned = match self.pending {
            Some(Pending::CheckoutSubmoduleCommit) => true,
            Some(Pending::RemoveSubmodule) => self.pending_subject == inspected,
            _ => false,
        };
        if orphaned {
            self.cancel();
        }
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
        Some(inspector_view(index, entry, checkout, self.address_base()))
    }

    pub fn inspector_copy(&self, field: usize) -> Option<String> {
        let (_, entry, checkout) = self.inspected()?;
        inspector_fields(entry, checkout, self.address_base()).into_iter().nth(field)?.copy
    }

    pub fn set_subtrees(&mut self, listing: Listing<SubtreeListing>) {
        self.subtrees = Some(listing);
    }

    pub fn set_hygiene(&mut self, report: BranchHygieneReport) {
        self.health.selected.clear();
        self.cancel_selected_removal();
        self.hygiene = Some(report);
        if self.pending == Some(Pending::RemoveBranch) && self.pending_branch().is_none() {
            self.cancel();
        }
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
        self.hygiene.as_ref().map(|report| {
            copy::health_base(report.base_ref_name.trim_start_matches(LOCAL_BRANCH_PREFIX))
        })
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
        if let Some(name) = name {
            if !self.health.selected.remove(&name) {
                self.health.selected.insert(name);
            }
            self.cancel_selected_removal();
        }
    }

    fn cancel_selected_removal(&mut self) {
        if self.pending == Some(Pending::RemoveSelectedBranches) {
            self.cancel();
        }
    }

    pub fn request_selected_removal(&mut self) -> Option<ConsequenceRequest> {
        if self.health.selected.is_empty() {
            return None;
        }
        self.pending = Some(Pending::RemoveSelectedBranches);
        let branch_names = self.health.selected.iter().cloned().collect();
        let operation = DestructiveOperation::DeleteBranches { branch_names, remote: None };
        Some(self.check_deletion(self.selected_subject(), operation))
    }

    pub fn confirm_selected_removal(
        &mut self,
    ) -> Option<Result<ManagementBatch, ManagementRefusal>> {
        if self.pending != Some(Pending::RemoveSelectedBranches) || self.pending_blocked() {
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
        self.pending_subject = self.worktree_path(index).map(str::to_owned);
        self.pending = Some(pending);
    }

    fn pending_worktree(&self, index: usize) -> Option<&Worktree> {
        let worktree = self.worktrees.as_ref()?.listed()?.get(index)?;
        (self.pending_subject.as_deref() == Some(worktree.path.as_str())).then_some(worktree)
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
            branch_name: worktree.head_oid.as_ref().and(worktree.branch_name.clone())?,
        };
        let subject = worktree.path.clone();
        let read = ConsequenceRead::Pending { checks_remote: false };
        Some(self.track(subject, operation, &read))
    }

    fn track(
        &mut self,
        subject: String,
        operation: DestructiveOperation,
        read: &ConsequenceRead,
    ) -> ConsequenceRequest {
        self.consequence_generation = self.consequence_generation.saturating_add(1);
        let generation = self.consequence_generation;
        let view = ConsequenceView::of(read);
        self.consequence = Some(TrackedConsequence { subject: subject.clone(), generation, view });
        ConsequenceRequest { operation, subject, generation }
    }

    pub fn set_consequence(&mut self, subject: &str, generation: u64, read: ConsequenceRead) {
        let read = match self.pending {
            Some(Pending::RemoveWorktreeWithBranch(_)) => read,
            _ => read.or_unchecked(),
        };
        match self.consequence.as_mut() {
            Some(tracked) if tracked.generation == generation && tracked.subject == subject => {
                tracked.view = ConsequenceView::of(&read);
            }
            _ => {}
        }
    }

    pub fn consequence_view(&self) -> ConsequenceView {
        let mut view = self
            .pending
            .map_or_else(ConsequenceView::none, |pending| self.consequence_view_for(pending));
        let closing = self.closing_terminals();
        if !closing.is_empty() {
            let programs = closing.iter().flat_map(|folder| &folder.programs);
            let programs: Vec<String> =
                programs.map(|name| escape_control(name).to_string()).collect();
            view.lines.push(copy::removal_closes_terminal(&programs).into());
        }
        view
    }

    pub fn set_terminal_folders(&mut self, folders: Vec<TerminalFolder>, agents: AgentFolders) {
        self.terminal_folders = folders;
        self.agent_folders = agents;
    }

    pub fn limit_terminal(&self, target: ContextTarget) -> ContextTarget {
        target.offering_terminal(&self.agent_folders)
    }

    fn closing_terminals(&self) -> Vec<&TerminalFolder> {
        let removed = self.removal_path();
        let closes = |folder: &&TerminalFolder| removed.as_ref() == Some(&folder.path);
        self.terminal_folders.iter().filter(closes).collect()
    }

    pub fn removal_path(&self) -> Option<PathBuf> {
        match self.pending? {
            Pending::RemoveWorktree(index)
            | Pending::ForceRemoveWorktree(index)
            | Pending::RemoveWorktreeWithBranch(index) => {
                self.pending_worktree(index).map(|worktree| PathBuf::from(&worktree.path))
            }
            _ => None,
        }
    }

    fn consequence_view_for(&self, pending: Pending) -> ConsequenceView {
        let subject = match pending {
            Pending::RemoveWorktreeWithBranch(index) => {
                self.worktree_path(index).map(str::to_owned)
            }
            Pending::DropStash | Pending::RemoveBranch => self.pending_subject.clone(),
            Pending::RemoveSelectedBranches => Some(self.selected_subject()),
            _ => return ConsequenceView::none(),
        };
        self.consequence
            .as_ref()
            .filter(|tracked| subject.as_ref() == Some(&tracked.subject))
            .map_or_else(ConsequenceView::unconfirmed, |tracked| tracked.view.clone())
    }

    fn selected_subject(&self) -> String {
        self.health.selected.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    fn check_deletion(
        &mut self,
        subject: String,
        operation: DestructiveOperation,
    ) -> ConsequenceRequest {
        self.track(subject, operation, &ConsequenceRead::Checking)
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

    pub fn request_subtree_address(
        &mut self,
        plan: SubtreeFetchPlan,
    ) -> Result<Option<SubtreeFetchPlan>, ManagementRefusal> {
        let TransportOperation::PullSubtree { request } = &plan.request else {
            return Ok(Some(plan));
        };
        if request.address_confirmed {
            return Ok(Some(plan));
        }
        let url = &request.remote_url;
        let Some(server) = engine_git::remote_credential_identity(url)
            .map_err(|_| ManagementRefusal::SubtreeSpec)?
        else {
            return Ok(Some(plan));
        };
        let subject = join(
            [
                Some(copy::subtree_address_host(server.host())),
                engine_git::remote_login(url).map(copy::subtree_address_user),
                Some(copy::subtree_address_line(url)),
            ]
            .into_iter()
            .flatten(),
        );
        self.subtree_address = Some((plan, subject));
        self.pending = Some(Pending::SubtreeAddress);
        Ok(None)
    }

    pub fn take_subtree_address(&mut self) -> Option<SubtreeFetchPlan> {
        if self.pending != Some(Pending::SubtreeAddress) {
            return None;
        }
        self.pending = None;
        let (mut plan, _) = self.subtree_address.take()?;
        if let TransportOperation::PullSubtree { request } = &mut plan.request {
            request.address_confirmed = true;
        }
        Some(plan)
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
            Pending::DropStash | Pending::RemoveBranch | Pending::RemoveSelectedBranches => {
                !self.consequence_view_for(pending).confirmable
            }
            Pending::RemoveSubmodule
            | Pending::CheckoutSubmoduleCommit
            | Pending::RemoveRemote
            | Pending::RebindTeamDocuments
            | Pending::SubtreeAddress => false,
        }
    }

    fn leases_confirmed(&self) -> bool {
        !self.leases_reading && self.leases.as_ref().is_some_and(|leases| leases.listed().is_some())
    }

    fn worktree_clear(&self, index: usize) -> bool {
        self.leases_confirmed()
            && self.live_lease(index).is_none()
            && !self.worktree_bisecting(index)
    }

    fn live_lease(&self, index: usize) -> Option<&AgentWorktreeLease> {
        let worktree = self.worktrees.as_ref()?.listed()?.get(index)?;
        live_lease_for(self.leases.as_ref(), worktree)
    }

    fn worktree_bisecting(&self, index: usize) -> bool {
        self.worktree_path(index).is_some_and(|path| self.bisecting.contains(path))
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

    pub fn request_drop(
        &mut self,
        index: usize,
        stashes: &[StashEntry],
    ) -> Option<ConsequenceRequest> {
        self.pending_subject = stashes.get(index).map(|stash| stash.oid.clone());
        self.pending = Some(Pending::DropStash);
        self.consequence = None;
        let oid = self.pending_subject.clone()?;
        let operation = DestructiveOperation::DropStash { oid: oid.clone() };
        Some(self.check_deletion(oid, operation))
    }

    pub fn request_submodule_removal(&mut self, index: usize) {
        self.pending_subject = self.submodule_path(index);
        self.pending = Some(Pending::RemoveSubmodule);
    }

    pub fn request_submodule_checkout(&mut self, index: usize) {
        if self.checkout_target(index).is_some() {
            self.pending_subject = self.submodule_path(index);
            self.pending = Some(Pending::CheckoutSubmoduleCommit);
        }
    }

    pub fn request_branch_removal(&mut self, index: usize) -> Option<ConsequenceRequest> {
        self.pending_subject = self.health_row_at(index).map(|row| row.branch_name.clone());
        self.pending = Some(Pending::RemoveBranch);
        self.consequence = None;
        let name = self.pending_subject.clone()?;
        let operation =
            DestructiveOperation::DeleteBranches { branch_names: vec![name.clone()], remote: None };
        Some(self.check_deletion(name, operation))
    }

    pub fn request_remote_removal(&mut self, index: usize) {
        self.pending_subject = self.remotes.get(index).map(|remote| remote.name.clone());
        self.pending = Some(Pending::RemoveRemote);
    }

    fn pending_stash<'a>(&self, stashes: &'a [StashEntry]) -> Option<&'a StashEntry> {
        stashes.iter().find(|stash| self.pending_subject.as_ref() == Some(&stash.oid))
    }

    fn pending_remote(&self) -> Option<&RemoteEntry> {
        self.remotes.iter().find(|remote| self.pending_subject.as_ref() == Some(&remote.name))
    }

    fn pending_branch(&self) -> Option<(usize, &BranchHealthRow)> {
        let rows = &self.hygiene.as_ref()?.health.as_ref()?.rows;
        rows.iter()
            .enumerate()
            .find(|(_, row)| self.pending_subject.as_ref() == Some(&row.branch_name))
    }

    fn pending_submodule(&self) -> Option<usize> {
        let entries = &self.submodules.as_ref()?.listed()?.entries;
        entries.iter().position(|entry| self.pending_subject.as_ref() == Some(&entry.path))
    }

    pub fn retire_pending(&mut self, stashes: &[StashEntry]) {
        let gone = match self.pending {
            Some(Pending::DropStash) => self.pending_stash(stashes).is_none(),
            Some(Pending::RemoveRemote) => self.pending_remote().is_none(),
            _ => false,
        };
        if gone {
            self.cancel();
        }
    }

    pub fn pending_refusal(&self) -> ::texts::Text {
        match self.pending {
            Some(
                Pending::RemoveWorktree(index)
                | Pending::ForceRemoveWorktree(index)
                | Pending::RemoveWorktreeWithBranch(index)
                | Pending::BreakLease(index),
            ) if self.pending_worktree(index).is_none() => copy::WORKTREE_ROW_CHANGED,
            Some(
                Pending::RemoveWorktree(index)
                | Pending::ForceRemoveWorktree(index)
                | Pending::RemoveWorktreeWithBranch(index),
            ) if self.worktree_bisecting(index) => copy::WORKTREE_REMOVE_BISECT,
            _ => copy::WORKTREE_LEASE_REFUSAL,
        }
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.pending_subject = None;
        self.subtree_address = None;
        self.consequence = None;
    }

    pub fn confirmation(&self, stashes: &[StashEntry]) -> Option<ManagementConfirmation> {
        let (title, warning, confirm, subject) = match self.pending? {
            Pending::RemoveWorktree(index) if self.workspaces => {
                let worktree = self.pending_worktree(index)?;
                (
                    copy::WORKSPACE_FORGET_TITLE.as_str(),
                    copy::WORKSPACE_FORGET_WARNING.as_str(),
                    copy::WORKSPACE_FORGET.as_str(),
                    copy::remove_subject(&worktree.path),
                )
            }
            Pending::RemoveWorktree(index) => {
                let worktree = self.pending_worktree(index)?;
                (
                    copy::REMOVE_WORKTREE_TITLE.as_str(),
                    copy::REMOVE_WORKTREE_WARNING.as_str(),
                    copy::COMMON_REMOVE.as_str(),
                    copy::remove_subject(&worktree.path),
                )
            }
            Pending::ForceRemoveWorktree(index) => {
                let worktree = self.pending_worktree(index)?;
                (
                    copy::FORCE_REMOVE_WORKTREE_TITLE.as_str(),
                    copy::FORCE_REMOVE_WORKTREE_WARNING.as_str(),
                    copy::WORKTREE_FORCE_REMOVE.as_str(),
                    copy::remove_subject(&worktree.path),
                )
            }
            Pending::RemoveWorktreeWithBranch(index) => {
                let worktree = self.pending_worktree(index)?;
                (
                    copy::REMOVE_WORKTREE_BRANCH_TITLE.as_str(),
                    copy::REMOVE_WORKTREE_BRANCH_WARNING.as_str(),
                    copy::WORKTREE_REMOVE_WITH_BRANCH.as_str(),
                    copy::remove_subject(&worktree.path),
                )
            }
            Pending::Prune => {
                let paths = self.prunable_paths();
                if paths.is_empty() {
                    return None;
                }
                (
                    copy::PRUNE_TITLE.as_str(),
                    copy::PRUNE_WARNING.as_str(),
                    copy::WORKTREES_PRUNE.as_str(),
                    join(paths),
                )
            }
            Pending::BreakLease(index) => {
                self.pending_worktree(index)?;
                let lease = self.live_lease(index)?;
                (
                    copy::LEASE_BREAK_TITLE.as_str(),
                    copy::LEASE_BREAK_WARNING.as_str(),
                    copy::LEASE_BREAK.as_str(),
                    copy::lease_detail(&lease.owner, &lease.task_id),
                )
            }
            Pending::DropStash => {
                let stash = self.pending_stash(stashes)?;
                (
                    copy::DROP_STASH_TITLE.as_str(),
                    copy::DROP_STASH_WARNING.as_str(),
                    copy::STASH_DROP.as_str(),
                    copy::drop_subject(&stash_label(stash)),
                )
            }
            Pending::RemoveSubmodule => (
                copy::REMOVE_SUBMODULE_TITLE.as_str(),
                copy::REMOVE_SUBMODULE_WARNING.as_str(),
                copy::COMMON_REMOVE.as_str(),
                copy::remove_submodule_subject(&self.submodule_path(self.pending_submodule()?)?),
            ),
            Pending::CheckoutSubmoduleCommit => {
                let index = self.pending_submodule()?;
                (
                    copy::CHECKOUT_SUBMODULE_TITLE.as_str(),
                    copy::CHECKOUT_SUBMODULE_WARNING.as_str(),
                    copy::SUBMODULE_CHECKOUT_COMMIT.as_str(),
                    copy::checkout_submodule_subject(
                        &self.submodule_path(index)?,
                        &short_oid(&self.checkout_target(index)?),
                    ),
                )
            }
            Pending::RemoveRemote => {
                let remote = self.pending_remote()?;
                (
                    copy::REMOVE_REMOTE_TITLE.as_str(),
                    copy::REMOVE_REMOTE_WARNING.as_str(),
                    copy::COMMON_REMOVE.as_str(),
                    copy::remove_remote_subject(&remote.name),
                )
            }
            Pending::RebindTeamDocuments => {
                let plan = self.rebind.as_ref()?;
                (
                    copy::REBIND_TITLE.as_str(),
                    copy::REBIND_WARNING.as_str(),
                    copy::REBIND_CONFIRM.as_str(),
                    copy::rebind_subject(
                        plan.documents,
                        plan.trusted_devices,
                        &plan.unreachable,
                        &plan.repository,
                    ),
                )
            }
            Pending::SubtreeAddress => {
                let (_, subject) = self.subtree_address.as_ref()?;
                (
                    copy::SUBTREE_ADDRESS_TITLE.as_str(),
                    copy::SUBTREE_ADDRESS_WARNING.as_str(),
                    copy::SUBTREE_ADDRESS_CONFIRM.as_str(),
                    subject.clone(),
                )
            }
            Pending::RemoveBranch => {
                let (_, row) = self.pending_branch()?;
                (
                    copy::REMOVE_BRANCH_TITLE.as_str(),
                    copy::REMOVE_BRANCH_WARNING.as_str(),
                    copy::HEALTH_REMOVE.as_str(),
                    copy::remove_branch_subject(&row.branch_name),
                )
            }
            Pending::RemoveSelectedBranches => (
                copy::REMOVE_BRANCHES_TITLE.as_str(),
                copy::REMOVE_BRANCH_WARNING.as_str(),
                copy::HEALTH_REMOVE_SELECTED.as_str(),
                copy::remove_branches_subject(self.health.selected.len()),
            ),
        };
        Some(ManagementConfirmation { title, warning, confirm, subject })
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
                let plan =
                    if self.workspaces { forget_workspace_plan } else { remove_worktree_plan };
                self.worktrees.as_ref()?.listed()?.get(index).map(plan)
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
                        confirm_without_backup: false,
                        confirmed_unsaved_paths: Vec::new(),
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
            Pending::BreakLease(_) | Pending::RebindTeamDocuments | Pending::SubtreeAddress => None,
            Pending::DropStash => self.pending_stash(stashes).map(drop_stash_plan),
            Pending::RemoveBranch => {
                self.pending_branch().and_then(|(index, _)| self.branch_removal_plan(index))
            }
            Pending::RemoveSelectedBranches => None,
            Pending::RemoveRemote => self.pending_remote().map(remove_remote_plan),
            Pending::RemoveSubmodule => self
                .pending_submodule()
                .and_then(|index| self.submodule_plan(ManagementAction::RemoveSubmodule(index))),
            Pending::CheckoutSubmoduleCommit => self.pending_submodule().and_then(|index| {
                self.submodule_plan(ManagementAction::CheckoutSubmoduleCommit(index))
            }),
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
        engine_git::validated_team_document_identifier(document)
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
        job: ::texts::Text,
        failure: ::texts::Text,
    ) -> Result<TeamDocumentNamePlan, ManagementRefusal> {
        Ok(RequestPlan { request: self.team_document_name()?.to_owned(), job, failure })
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

    pub fn open_submodule_add(&mut self) {
        self.clear_drafts();
        self.submodule_form = Some(SubmoduleForm::Add);
    }

    pub fn open_submodule_address(&mut self, index: usize) {
        if let Some(path) = self.submodule_path(index) {
            self.clear_drafts();
            self.submodule_form = Some(SubmoduleForm::Address { path });
        }
    }

    pub fn submodule_form(&self) -> Option<&SubmoduleForm> {
        self.submodule_form.as_ref()
    }

    fn address_base(&self) -> Option<&str> {
        self.submodules.as_ref()?.listed()?.address_base.as_deref()
    }

    pub fn submodule_address_preview(&self) -> Option<String> {
        self.submodule_form.as_ref()?;
        let written = self.drafts[PRIMARY_FIELD].trim();
        is_relative_address(written).then(|| {
            let base = self.address_base();
            resolution_line(base, resolve_address(base, written).map(String::from))
        })
    }

    pub fn submit_submodule_form(&self) -> Result<SubmoduleSubmission, ManagementRefusal> {
        let url = self.drafts[PRIMARY_FIELD].trim().to_owned();
        if url.is_empty() {
            return Err(ManagementRefusal::SubmoduleSpec);
        }
        let resolved_url = match self.address_base() {
            Some(base) if is_relative_address(&url) => {
                let resolved = resolve_address(Some(base), &url)
                    .map_err(|_| ManagementRefusal::SubmoduleAddress)?;
                Some(resolved.as_str().to_owned())
            }
            _ => None,
        };
        match self.submodule_form.as_ref() {
            Some(SubmoduleForm::Address { path }) => {
                Ok(SubmoduleSubmission::Address(ManagementPlan {
                    operation: MutationOperation::SetSubmoduleUrl {
                        submodule_path: path.clone(),
                        url,
                        resolved_url,
                    },
                    job: copy::JOB_CHANGING_SUBMODULE_URL,
                    failure: copy::SUBMODULE_URL_FAILED,
                }))
            }
            Some(SubmoduleForm::Add) => {
                let path = self.drafts[SECONDARY_FIELD].trim();
                if path.is_empty() {
                    return Err(ManagementRefusal::SubmoduleSpec);
                }
                let branch = self.drafts[TERTIARY_FIELD].trim();
                let request = SubmoduleAddRequest {
                    url,
                    path: path.to_owned(),
                    branch: (!branch.is_empty()).then(|| branch.to_owned()),
                    resolved_url,
                };
                Ok(SubmoduleSubmission::Add(RequestPlan {
                    request: TransportOperation::AddSubmodule { request },
                    job: copy::JOB_ADDING_SUBMODULE,
                    failure: copy::SUBMODULE_ADD_FAILED,
                }))
            }
            None => Err(ManagementRefusal::SubmoduleSpec),
        }
    }

    pub fn submodule_plan(&self, action: ManagementAction) -> Option<ManagementPlan> {
        let (operation, job, failure) = match action {
            ManagementAction::InitSubmodule(index) => (
                MutationOperation::InitSubmodule { submodule_path: self.submodule_path(index)? },
                copy::JOB_INITIALISING_SUBMODULE,
                copy::SUBMODULE_INIT_FAILED,
            ),
            ManagementAction::SyncSubmoduleUrl(index) => (
                MutationOperation::SyncSubmoduleUrl { submodule_path: self.submodule_path(index)? },
                copy::JOB_SYNCING_SUBMODULE_URL,
                copy::SUBMODULE_SYNC_URL_FAILED,
            ),
            ManagementAction::UpdateSubmodule(index) => (
                MutationOperation::UpdateSubmoduleToRecordedCommit {
                    submodule_path: self.submodule_path(index)?,
                },
                copy::JOB_UPDATING_SUBMODULE,
                copy::SUBMODULE_UPDATE_FAILED,
            ),
            ManagementAction::RemoveSubmodule(index) => (
                MutationOperation::RemoveSubmodule { submodule_path: self.submodule_path(index)? },
                copy::JOB_REMOVING_SUBMODULE,
                copy::SUBMODULE_REMOVE_FAILED,
            ),
            ManagementAction::CheckoutSubmoduleCommit(index) => (
                MutationOperation::CheckoutSubmoduleCommit {
                    submodule_path: self.submodule_path(index)?,
                    commit_oid: self.checkout_target(index)?,
                },
                copy::JOB_CHECKING_OUT_SUBMODULE,
                copy::SUBMODULE_CHECKOUT_FAILED,
            ),
            _ => return None,
        };
        Some(ManagementPlan { operation, job, failure })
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
        let shown = drafted && !repository.is_empty();
        let prefilled = match &self.subtree_draft {
            Some(SubtreeDraft::Existing { prefix, prefilled, .. }) if *prefix == entry.prefix => {
                prefilled.as_deref()
            }
            _ => None,
        };
        let typed = shown && prefilled.map(str::trim) != Some(repository);
        let remote_url = if shown {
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
            typed,
        })
    }

    pub fn subtree_pull_plan(&self, index: usize) -> Result<SubtreeFetchPlan, ManagementRefusal> {
        let target = self.subtree_target(index)?;
        Ok(RequestPlan {
            request: TransportOperation::PullSubtree {
                request: SubtreePullRequest {
                    prefix: target.prefix,
                    remote_url: target.remote_url,
                    git_ref: target.git_ref,
                    squash: target.drafted && self.option_enabled,
                    address_confirmed: target.typed,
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
        if matches!(
            &self.subtree_draft,
            Some(SubtreeDraft::Existing { mode: open, prefix: named, .. })
                if *open == mode && *named == prefix
        ) {
            return Ok(false);
        }
        let remote = entry.remote_hint.clone().filter(|hint| !hint.is_empty());
        self.clear_drafts();
        self.subtree_draft = Some(SubtreeDraft::Existing {
            mode,
            prefix: prefix.clone(),
            prefilled: remote.clone(),
        });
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
            Some(SubtreeDraft::Existing { mode, prefix, .. }) => {
                let index = self.subtree_index(prefix)?;
                match mode {
                    SubtreeMode::Pull => {
                        self.subtree_pull_plan(index).map(SubtreeSubmission::Fetch)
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
                lfs_allowed: Vec::new(),
            },
            job: copy::JOB_PUSHING_SUBTREE,
            failure: copy::SUBTREE_PUSH_FAILED,
        })
    }

    pub fn add_subtree(&self) -> Result<SubtreeFetchPlan, ManagementRefusal> {
        let (Some(prefix), Some(remote_url)) =
            (single_word(&self.drafts[PRIMARY_FIELD]), single_word(&self.drafts[SECONDARY_FIELD]))
        else {
            return Err(ManagementRefusal::SubtreeSpec);
        };
        let git_ref = ref_word(&self.drafts[TERTIARY_FIELD])?;
        let squash = self.option_enabled;
        Ok(RequestPlan {
            request: TransportOperation::AddSubtree {
                request: SubtreeAddRequest {
                    prefix: prefix.to_owned(),
                    remote_url: remote_url.to_owned(),
                    git_ref: git_ref.to_owned(),
                    squash,
                    address_confirmed: true,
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
            .map(|target| self.limit_terminal(target))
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
                    copy::COMMON_REFRESH.as_str(),
                )),
                (selected > 0).then_some((
                    ManagementAction::RemoveSelected,
                    copy::HEALTH_REMOVE_SELECTED.as_str(),
                )),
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
                rows_or(stashes.iter().enumerate().map(stash_row), copy::STASH_EMPTY.as_str())
            }
            Some(ManagementTab::Submodules) => match &self.submodules {
                None | Some(Listing::Pending) => ManagementBody::Loading,
                Some(Listing::Unavailable(_)) => {
                    ManagementBody::Notice(copy::SUBMODULE_EMPTY.as_str())
                }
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
                    rows_or(entries.chain(issues).chain(truncated), copy::SUBMODULE_EMPTY.as_str())
                }
            },
            Some(ManagementTab::Subtrees) => match &self.subtrees {
                None | Some(Listing::Pending) => ManagementBody::Loading,
                Some(Listing::Unavailable(_)) => {
                    ManagementBody::Notice(copy::SUBTREE_EMPTY.as_str())
                }
                Some(Listing::Listed(listing)) => {
                    let entries = listing.entries.iter().enumerate().map(subtree_row);
                    if listing.complete {
                        rows_or(entries, copy::SUBTREE_EMPTY.as_str())
                    } else {
                        ManagementBody::Incomplete(entries.collect())
                    }
                }
            },
            Some(ManagementTab::Remotes) => {
                let rows = self.remotes.iter().enumerate();
                let by_hand = self.fetch_by_hand.as_ref();
                rows_or(rows.map(|row| remote_row(row, by_hand)), copy::REMOTES_EMPTY.as_str())
            }
            Some(ManagementTab::TeamDocuments) => {
                ManagementBody::Notice(copy::TEAM_DOCUMENTS_HINT.as_str())
            }
            Some(ManagementTab::BranchHealth) => match &self.hygiene {
                None => ManagementBody::Loading,
                Some(report) => match &report.health {
                    None => ManagementBody::Notice(copy::HEALTH_EMPTY.as_str()),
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
    copy::stash_label(stash.index, &stash_row_label(stash))
}

pub fn branch_busy_blocker(error: &Error) -> Option<String> {
    match error {
        Error::WorktreeOccupiedByAgent { .. } => Some(error.to_string()),
        Error::RepositoryLeaseBusy { .. } | Error::RepositoryScopeBusy => {
            Some(copy::COMMON_REPOSITORY_MUTATION_LEASE_HELD_BY_ANOTHER.to_owned())
        }
        Error::WorktreeLockedByAgent { .. } => {
            Some(copy::COMMON_WORKTREE_LOCKED_BY_AN_AGENT.to_owned())
        }
        _ => None,
    }
}

fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts.into_iter().collect::<Vec<_>>().join(symbols::DETAIL_SEPARATOR)
}

pub fn worktree_unavailable_line(reason: WorktreeUnavailableReason) -> ::texts::Text {
    match reason {
        WorktreeUnavailableReason::Missing => copy::WORKTREE_MISSING,
        WorktreeUnavailableReason::PermissionDenied => copy::WORKTREE_DENIED,
        WorktreeUnavailableReason::InvalidRepository => copy::WORKTREE_INVALID,
    }
}

pub fn remove_worktree_plan(worktree: &Worktree) -> ManagementPlan {
    remove_worktree_plan_forced(worktree, WORKTREE_REMOVE_WITHOUT_FORCE)
}

fn forget_workspace_plan(worktree: &Worktree) -> ManagementPlan {
    ManagementPlan {
        operation: MutationOperation::RemoveWorktreeRegistration {
            worktree_path: worktree.path.clone(),
        },
        job: copy::JOB_REMOVING_WORKTREE,
        failure: copy::WORKTREE_REMOVE_FAILED,
    }
}

fn remove_worktree_plan_forced(worktree: &Worktree, force: u8) -> ManagementPlan {
    let operation = if worktree.prunable || worktree.unavailable_reason.is_some() {
        MutationOperation::RemoveWorktreeRegistration { worktree_path: worktree.path.clone() }
    } else {
        MutationOperation::RemoveWorktree {
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
            worktree_path: worktree.path.clone(),
            force,
        }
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

fn remote_row(
    (index, remote): (usize, &RemoteEntry),
    fetch_by_hand: Option<&BTreeSet<String>>,
) -> ManagementRow {
    let mut actions = vec![
        (ManagementAction::EditRemote(index), copy::COMMON_EDIT.as_str()),
        (ManagementAction::RemoveRemote(index), copy::COMMON_REMOVE.as_str()),
    ];
    let mut detail = remote.sanitized_url.clone();
    if let Some(by_hand) = fetch_by_hand {
        let toggle = if by_hand.contains(&remote.name) {
            detail = copy::remote_fetched_by_hand(&detail);
            copy::FETCH_AUTOMATICALLY.as_str()
        } else {
            copy::COMMON_ONLY_BY_HAND.as_str()
        };
        actions.push((ManagementAction::ToggleFetchByHand(index), toggle));
    }
    ManagementRow { label: remote.name.clone(), detail, actions }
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
    bisecting: bool,
) -> Option<::texts::Text> {
    if worktree.is_current {
        Some(copy::WORKTREE_REMOVE_CURRENT)
    } else if worktree.locked {
        Some(copy::WORKTREE_REMOVE_LOCKED)
    } else if lease.is_some() {
        Some(copy::WORKTREE_REMOVE_LEASED)
    } else if bisecting {
        Some(copy::WORKTREE_REMOVE_BISECT)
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
            (ManagementAction::ApplyStash(index), copy::COMMON_APPLY.as_str()),
            (ManagementAction::PopStash(index), copy::STASH_POP.as_str()),
            (ManagementAction::DropStash(index), copy::STASH_DROP.as_str()),
        ],
    }
}

fn presence_line(presence: &SubmodulePresence) -> String {
    match presence {
        SubmodulePresence::Missing => copy::SUBMODULE_MISSING.to_owned(),
        SubmodulePresence::Empty => copy::SUBMODULE_EMPTY_DIRECTORY.to_owned(),
        SubmodulePresence::NotARepository => copy::COMMON_NOT_A_REPOSITORY.to_owned(),
        SubmodulePresence::Present => copy::SUBMODULE_PRESENT.to_owned(),
        SubmodulePresence::Refused { reason } => refused_line(*reason),
    }
}

fn open_failure_reason(reason: SubmoduleOpenFailure) -> ::texts::Text {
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
    let head_value = pin_field(copy::COMMON_HEAD_PIN, head).value;
    match (head, index) {
        (SubmodulePin::Pinned { oid: head_oid }, SubmoduleIndexPin::Staged { oid })
            if head_oid == oid =>
        {
            vec![field_line(copy::COMMON_PINNED.as_str(), &head_value)]
        }
        (_, SubmoduleIndexPin::Absent | SubmoduleIndexPin::NotGitlink) => {
            vec![field_line(copy::COMMON_HEAD_PIN.as_str(), &head_value)]
        }
        _ => {
            let index_value = index_pin_fields(index).into_iter().next().map(|field| field.value);
            std::iter::once(field_line(copy::COMMON_HEAD_PIN.as_str(), &head_value))
                .chain(index_value.map(|value| field_line(copy::COMMON_INDEX_PIN.as_str(), &value)))
                .collect()
        }
    }
}

fn field_line(label: &str, value: &str) -> String {
    format!("{label} {value}")
}

fn dirty_line(dirty: &SubmoduleDirty) -> String {
    match dirty {
        SubmoduleDirty::Clean => copy::COMMON_CLEAN.to_owned(),
        SubmoduleDirty::Dirty { modified, staged, untracked, .. } => {
            copy::dirty_counts(*modified, *staged, *untracked)
        }
        SubmoduleDirty::Unknown { reason } => copy::dirty_unknown(*reason),
    }
}

fn refused_line(reason: SubmoduleRefusal) -> String {
    copy::submodule_refused(texts::errors::shown(engine_git::submodule_refusal_text(reason)))
}

fn checkout_line(checkout: &SubmoduleCheckout) -> String {
    match checkout {
        SubmoduleCheckout::Missing => copy::SUBMODULE_MISSING.to_owned(),
        SubmoduleCheckout::NotARepository => copy::COMMON_NOT_A_REPOSITORY.to_owned(),
        SubmoduleCheckout::Refused { reason } => refused_line(*reason),
        SubmoduleCheckout::Unreadable { reason } => copy::submodule_state_with_reason(
            copy::COMMON_UNREADABLE.as_str(),
            open_failure_reason(*reason).as_str(),
        ),
        SubmoduleCheckout::Available { .. } => copy::COMMON_AVAILABLE.to_owned(),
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
        actions: vec![(
            ManagementAction::InspectSubmodule(index),
            copy::SUBMODULE_INSPECT.as_str(),
        )],
    }
}

fn resolution_line(base: Option<&str>, resolved: shared_errors::Result<String>) -> String {
    match (resolved, base) {
        (Ok(resolved), _) => resolved,
        (Err(_), None) => copy::SUBMODULE_BASE_MISSING.to_owned(),
        (Err(_), Some(remote)) => copy::submodule_address_unresolved(remote),
    }
}

fn resolved_field(metadata: &SubmoduleMetadata, base: Option<&str>) -> Option<InspectorField> {
    let SubmoduleMetadata::Configured { url: Some(url), .. } = metadata else {
        return None;
    };
    is_relative_address(&url.display).then(|| {
        let line = resolution_line(base, resolve_recorded(base, &url.display));
        plain_field(copy::SUBMODULE_FIELD_RESOLVED, line)
    })
}

fn plain_field(label: ::texts::Text, text: impl Into<String>) -> InspectorField {
    InspectorField { label, value: text.into(), copy: None }
}

fn oid_field(label: ::texts::Text, value: String, oid: &str) -> InspectorField {
    InspectorField { label, value, copy: Some(oid.to_owned()) }
}

fn pin_field(label: ::texts::Text, pin: &SubmodulePin) -> InspectorField {
    match pin {
        SubmodulePin::Pinned { oid } => oid_field(label, short_oid(oid), oid),
        SubmodulePin::Absent | SubmodulePin::Unborn => plain_field(label, copy::PIN_ABSENT),
        SubmodulePin::NotGitlink => plain_field(label, copy::PIN_NOT_GITLINK),
        SubmodulePin::Unavailable => plain_field(label, copy::PIN_UNAVAILABLE),
    }
}

fn stage_field(label: ::texts::Text, stage: Option<&str>) -> InspectorField {
    match stage {
        Some(oid) => oid_field(label, short_oid(oid), oid),
        None => plain_field(label, copy::SUBMODULE_NO_STAGE),
    }
}

fn index_pin_fields(pin: &SubmoduleIndexPin) -> Vec<InspectorField> {
    let label = copy::COMMON_INDEX_PIN;
    match pin {
        SubmoduleIndexPin::Staged { oid } => vec![oid_field(label, short_oid(oid), oid)],
        SubmoduleIndexPin::Absent => vec![plain_field(label, copy::PIN_ABSENT)],
        SubmoduleIndexPin::NotGitlink => vec![plain_field(label, copy::PIN_NOT_GITLINK)],
        SubmoduleIndexPin::Unavailable => vec![plain_field(label, copy::PIN_UNAVAILABLE)],
        SubmoduleIndexPin::Conflicted { base, ours, theirs } => vec![
            plain_field(label, copy::PIN_CONFLICTED),
            stage_field(copy::COMMON_BASE, base.as_deref()),
            stage_field(copy::COMMON_OURS, ours.as_deref()),
            stage_field(copy::COMMON_THEIRS, theirs.as_deref()),
        ],
    }
}

fn scheme_line(scheme: SubmoduleUrlScheme) -> ::texts::Text {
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
    let label = copy::COMMON_URL;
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

fn answer_field(label: ::texts::Text, answer: Option<bool>) -> InspectorField {
    plain_field(
        label,
        match answer {
            Some(true) => copy::SUBMODULE_ANSWER_YES,
            Some(false) => copy::SUBMODULE_ANSWER_NO,
            None => copy::COMMON_UNKNOWN,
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
    let state = plain_field(copy::COMMON_CHECKOUT, checkout_line(checkout));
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
            plain_field(copy::COMMON_DIRTY, dirty_line(dirty)),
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
    let declared = matches!(entry.metadata, SubmoduleMetadata::Configured { .. });
    [
        declared.then_some((
            ManagementAction::OpenSubmoduleAddress(index),
            copy::SUBMODULE_CHANGE_URL.as_str(),
        )),
        uninitialised
            .then_some((ManagementAction::InitSubmodule(index), copy::SUBMODULE_INIT.as_str())),
        present.then_some((
            ManagementAction::SyncSubmoduleUrl(index),
            copy::SUBMODULE_SYNC_URL.as_str(),
        )),
        present.then_some((ManagementAction::UpdateSubmodule(index), copy::COMMON_UPDATE.as_str())),
        removable
            .then_some((ManagementAction::RemoveSubmodule(index), copy::COMMON_REMOVE.as_str())),
        openable.then_some((
            ManagementAction::OpenSubmodule(index),
            copy::COMMON_OPEN_OEFFNEN.as_str(),
        )),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn inspector_fields(
    entry: &SubmoduleEntry,
    checkout: &SubmoduleCheckout,
    address_base: Option<&str>,
) -> Vec<InspectorField> {
    [url_field(&entry.metadata)]
        .into_iter()
        .chain(resolved_field(&entry.metadata, address_base))
        .chain([pin_field(copy::COMMON_HEAD_PIN, &entry.head_pin)])
        .chain(index_pin_fields(&entry.index_pin))
        .chain([plain_field(copy::SUBMODULE_FIELD_PRESENCE, presence_line(&entry.presence))])
        .chain(checkout_fields(checkout))
        .collect()
}

fn inspector_view(
    index: usize,
    entry: &SubmoduleEntry,
    checkout: &SubmoduleCheckout,
    address_base: Option<&str>,
) -> SubmoduleInspectorView {
    let subtitle = match &entry.metadata {
        SubmoduleMetadata::Configured { name, .. } => copy::declared_name(name),
        SubmoduleMetadata::Undeclared => copy::SUBMODULE_UNDECLARED.to_owned(),
    };
    SubmoduleInspectorView {
        path: entry.path.clone(),
        subtitle,
        fields: inspector_fields(entry, checkout, address_base),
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
        .map(|_| (ManagementAction::CopySubtreeSplit(index), copy::SUBTREE_COPY_SPLIT.as_str()));
    let copy_last_sync =
        (ManagementAction::CopySubtreeLastSync(index), copy::SUBTREE_COPY_LAST_SYNC.as_str());
    ManagementRow {
        label: entry.prefix.clone(),
        detail: join([
            format!("{} {split}", copy::SUBTREE_SPLIT.as_str()),
            format!("{} {}", copy::SUBTREE_LAST_SYNC.as_str(), short_oid(&entry.last_sync_commit)),
        ]),
        actions: [
            Some((ManagementAction::PullSubtree(index), copy::SUBTREE_PULL)),
            Some((ManagementAction::PushSubtree(index), copy::SUBTREE_PUSH.as_str())),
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

fn reason_line(reason: BranchHealthReason) -> ::texts::Text {
    match reason {
        BranchHealthReason::Unknown => copy::COMMON_UNKNOWN,
        BranchHealthReason::Merged => copy::COMMON_MERGED,
        BranchHealthReason::Stale => copy::COMMON_STALE,
        BranchHealthReason::Diverged => copy::HEALTH_DIVERGED,
        BranchHealthReason::Current => copy::COMMON_CURRENT,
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
        None => symbols::UNKNOWN_VALUE.to_owned(),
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
        None => symbols::UNKNOWN_VALUE.to_owned(),
    };
    let removable = removable_entry(report, row).is_some();
    let chosen = selected.contains(&row.branch_name);
    HealthTableRow {
        label: if chosen {
            copy::marked(symbols::MARK_DONE, &row.branch_name)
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
                if chosen { copy::HEALTH_DESELECT.as_str() } else { copy::COMMON_SELECT.as_str() },
            )),
            row.tip_oid.is_some().then_some((
                ManagementAction::OpenHealthGraph(index),
                copy::HEALTH_OPEN_GRAPH.as_str(),
            )),
            removable
                .then_some((ManagementAction::RemoveBranch(index), copy::HEALTH_REMOVE.as_str())),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}
