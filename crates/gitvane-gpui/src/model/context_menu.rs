use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, BranchRef, BranchRenameRequest,
    BranchUpstreamRequest, CheckoutRequest, CommitMoveDirection, ContextTargetState, HistoryEdit,
    PatchApplyRequest, RebaseAvailability, ResetMode, ResetRequest, RevertRequest, StashEntry,
    TagAnnotation, TagCreateRequest,
};
use workspace_runtime::mutations::{MutationOperation, WorktreePlacement};

use super::management::{
    ManagementAction, ManagementConfirmation, ManagementPlan, apply_stash_plan, drop_stash_plan,
    pop_stash_plan,
};
use super::menu_highlight::{HighlightStep, MenuHighlight};
use super::operations::{OperationPlan, OperationRefusal, cherry_pick_plan};
use super::rebase::short_oid;
use super::repository_commands::CommandKind;
use super::working_tree::WorkingGroup;
use super::{IssueTarget, IssuesAction, RELEASE_MINIMUM_TAGS, RepositorySurface};
use crate::copy;
use crate::element_ids as ids;
use crate::shortcuts::{STAGE_SELECTED_ID, UNSTAGE_SELECTED_ID};

const FIRST_MAINLINE_PARENT: u32 = 1;
const ROOT_PARENT_COUNT: usize = 0;
const MERGE_PARENT_COUNT: usize = 1;
const SINGLE_PARENT_COUNT: usize = 1;
const MESSAGE_BODY_SEPARATOR: &str = "\n\n";
const NAME_STAGES: &[&str] = &[];
const BRANCH_STAGES: &[&str] = &[copy::PROMPT_CREATE_BRANCH];
const TAG_STAGES: &[&str] = &[copy::PROMPT_CREATE_TAG];
const ANNOTATED_TAG_STAGES: &[&str] = &[copy::PROMPT_CREATE_TAG, copy::PROMPT_TAG_ANNOTATION];
const WORKTREE_STAGES: &[&str] = &[copy::PROMPT_WORKTREE_NAME, copy::PROMPT_WORKTREE_PATH];
const EDIT_MESSAGE_STAGES: &[&str] = &[copy::PROMPT_EDIT_MESSAGE];
const RENAME_STAGES: &[&str] = &[copy::PROMPT_RENAME];
const UPSTREAM_STAGES: &[&str] = &[copy::PROMPT_SET_UPSTREAM];
const PATCH_STAGES: &[&str] = &[copy::PROMPT_PASTE_PATCH];

#[derive(Debug, Clone)]
pub enum Inspection<T> {
    Inspecting,
    Failed,
    Ready(T),
}

impl<T> Inspection<T> {
    fn check(&self, check: impl Fn(&T) -> Option<&'static str>) -> Option<&'static str> {
        match self {
            Self::Inspecting => Some(copy::MENU_REASON_INSPECTING),
            Self::Failed => Some(copy::MENU_REASON_INSPECT_FAILED),
            Self::Ready(value) => check(value),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ContextTarget {
    Branch(BranchRef, Inspection<RebaseAvailability>),
    Remote(BranchRef),
    Tag(String),
    Stash(StashEntry),
    Commit {
        sha: String,
        parent_labels: Vec<String>,
        summary: String,
        body: Option<String>,
        remote_branch: Option<String>,
        inspection: Inspection<ContextTargetState>,
    },
    WorkingFile {
        path: String,
        group: WorkingGroup,
    },
    File {
        index: usize,
        path: String,
    },
    Issue(IssueTarget),
    Worktree {
        index: usize,
        path: String,
        has_branch: bool,
        locked: bool,
        current: bool,
    },
    Header {
        name: String,
        tags: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextCommand {
    Checkout,
    CheckoutCommit,
    Merge,
    Rebase,
    Rename,
    Delete,
    DeleteTag,
    SetUpstream,
    Push,
    Pull,
    CreateTag,
    CreateAnnotatedTag,
    CreateWorktree,
    EditMessage,
    DropCommit,
    MoveDown,
    CreateBranch,
    CopyName,
    CopySha,
    Revert,
    ResetSoft,
    ResetMixed,
    ResetHard,
    ApplyStash,
    PopStash,
    DropStash,
    OpenDiff,
    CopyPath,
    OpenDefault,
    RevealFile,
    PurgeHistory,
    OpenIssue,
    StartWork,
    CopyKey,
    SelectCommit,
    CherryPick,
    RebaseFromHere,
    CompareWorkdir,
    ApplyPatch,
    PastePatch,
    StartPullRequest,
    CreatePatch,
    InspectWorktree,
    OpenWorktreeTab,
    RemoveWorktree,
    RemoveWorktreeWithBranch,
    StageFile,
    UnstageFile,
    IgnoreFile,
    OpenSettings,
    OpenRelease,
    ManageWorktrees,
    RefreshSubmodules,
}

impl ContextCommand {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checkout => copy::MENU_CHECKOUT,
            Self::CheckoutCommit => copy::MENU_CHECKOUT_COMMIT,
            Self::Merge => copy::MENU_MERGE_INTO_CURRENT,
            Self::Rebase => copy::MENU_REBASE_CURRENT_ONTO,
            Self::Rename => copy::MENU_RENAME_BRANCH,
            Self::Delete => copy::MENU_DELETE_BRANCH,
            Self::DeleteTag => copy::MENU_DELETE_TAG,
            Self::SetUpstream => copy::MENU_SET_UPSTREAM,
            Self::Push => copy::MENU_PUSH,
            Self::Pull => copy::MENU_PULL,
            Self::CreateTag => copy::MENU_CREATE_TAG,
            Self::CreateAnnotatedTag => copy::MENU_CREATE_ANNOTATED_TAG,
            Self::CreateWorktree => copy::MENU_CREATE_WORKTREE,
            Self::EditMessage => copy::MENU_EDIT_MESSAGE,
            Self::DropCommit => copy::MENU_DROP_COMMIT,
            Self::MoveDown => copy::MENU_MOVE_DOWN,
            Self::CreateBranch => copy::MENU_CREATE_BRANCH,
            Self::CopyName => copy::MENU_COPY_NAME,
            Self::CopySha => copy::MENU_COPY_SHA,
            Self::Revert => copy::MENU_REVERT,
            Self::ResetSoft => copy::MENU_RESET_SOFT,
            Self::ResetMixed => copy::MENU_RESET_MIXED,
            Self::ResetHard => copy::MENU_RESET_HARD,
            Self::ApplyStash => copy::MENU_APPLY_STASH,
            Self::PopStash => copy::MENU_POP_STASH,
            Self::DropStash => copy::MENU_DROP_STASH,
            Self::OpenDiff => copy::MENU_OPEN_DIFF,
            Self::CopyPath => copy::MENU_COPY_PATH,
            Self::OpenDefault => copy::MENU_OPEN_DEFAULT,
            Self::RevealFile => copy::MENU_REVEAL_FILE,
            Self::PurgeHistory => copy::MENU_PURGE_HISTORY,
            Self::OpenIssue => copy::MENU_OPEN_ISSUE,
            Self::StartWork => copy::ISSUE_START_WORK,
            Self::CopyKey => copy::MENU_COPY_KEY,
            Self::SelectCommit => copy::MENU_SELECT_COMMIT,
            Self::CherryPick => copy::OPS_CHERRY_PICK,
            Self::RebaseFromHere => copy::MENU_REBASE_FROM_HERE,
            Self::CompareWorkdir => copy::MENU_COMPARE_WORKDIR,
            Self::ApplyPatch => copy::MENU_APPLY_PATCH,
            Self::PastePatch => copy::MENU_PASTE_PATCH,
            Self::StartPullRequest => copy::MENU_START_PULL_REQUEST,
            Self::CreatePatch => copy::MENU_CREATE_PATCH,
            Self::InspectWorktree => copy::MENU_INSPECT_WORKTREE,
            Self::OpenWorktreeTab => copy::MENU_OPEN_WORKTREE_TAB,
            Self::RemoveWorktree => copy::MENU_REMOVE_WORKTREE,
            Self::RemoveWorktreeWithBranch => copy::MENU_REMOVE_WORKTREE_WITH_BRANCH,
            Self::StageFile => copy::MENU_STAGE_FILE,
            Self::UnstageFile => copy::MENU_UNSTAGE_FILE,
            Self::IgnoreFile => copy::MENU_IGNORE_FILE,
            Self::OpenSettings => copy::REPOSITORY_SETTINGS,
            Self::OpenRelease => copy::PALETTE_ACTION_RELEASE,
            Self::ManageWorktrees => copy::SECTION_ACTION_WORKTREES,
            Self::RefreshSubmodules => copy::SECTION_ACTION_SUBMODULES,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Checkout => ids::CONTEXT_SLUG_CHECKOUT,
            Self::CheckoutCommit => ids::CONTEXT_SLUG_CHECKOUT_COMMIT,
            Self::Merge => ids::CONTEXT_SLUG_MERGE,
            Self::Rebase => ids::CONTEXT_SLUG_REBASE,
            Self::Rename => ids::CONTEXT_SLUG_RENAME,
            Self::Delete => ids::CONTEXT_SLUG_DELETE,
            Self::DeleteTag => ids::CONTEXT_SLUG_DELETE_TAG,
            Self::SetUpstream => ids::CONTEXT_SLUG_SET_UPSTREAM,
            Self::Push => ids::CONTEXT_SLUG_PUSH,
            Self::Pull => ids::CONTEXT_SLUG_PULL,
            Self::CreateTag => ids::CONTEXT_SLUG_CREATE_TAG,
            Self::CreateAnnotatedTag => ids::CONTEXT_SLUG_CREATE_ANNOTATED_TAG,
            Self::CreateWorktree => ids::CONTEXT_SLUG_CREATE_WORKTREE,
            Self::EditMessage => ids::CONTEXT_SLUG_EDIT_MESSAGE,
            Self::DropCommit => ids::CONTEXT_SLUG_DROP_COMMIT,
            Self::MoveDown => ids::CONTEXT_SLUG_MOVE_DOWN,
            Self::CreateBranch => ids::CONTEXT_SLUG_CREATE_BRANCH,
            Self::CopyName => ids::CONTEXT_SLUG_COPY_NAME,
            Self::CopySha => ids::CONTEXT_SLUG_COPY_SHA,
            Self::Revert => ids::CONTEXT_SLUG_REVERT,
            Self::ResetSoft => ids::CONTEXT_SLUG_RESET_SOFT,
            Self::ResetMixed => ids::CONTEXT_SLUG_RESET_MIXED,
            Self::ResetHard => ids::CONTEXT_SLUG_RESET_HARD,
            Self::ApplyStash => ids::CONTEXT_SLUG_APPLY_STASH,
            Self::PopStash => ids::CONTEXT_SLUG_POP_STASH,
            Self::DropStash => ids::CONTEXT_SLUG_DROP_STASH,
            Self::OpenDiff => ids::CONTEXT_SLUG_OPEN_DIFF,
            Self::CopyPath => ids::CONTEXT_SLUG_COPY_PATH,
            Self::OpenDefault => ids::CONTEXT_SLUG_OPEN_DEFAULT,
            Self::RevealFile => ids::CONTEXT_SLUG_REVEAL_FILE,
            Self::PurgeHistory => ids::CONTEXT_SLUG_PURGE_HISTORY,
            Self::OpenIssue => ids::CONTEXT_SLUG_OPEN_ISSUE,
            Self::StartWork => ids::CONTEXT_SLUG_START_WORK,
            Self::CopyKey => ids::CONTEXT_SLUG_COPY_KEY,
            Self::SelectCommit => ids::CONTEXT_SLUG_SELECT_COMMIT,
            Self::CherryPick => ids::CONTEXT_SLUG_CHERRY_PICK,
            Self::RebaseFromHere => ids::CONTEXT_SLUG_REBASE_FROM_HERE,
            Self::CompareWorkdir => ids::CONTEXT_SLUG_COMPARE_WORKDIR,
            Self::ApplyPatch => ids::CONTEXT_SLUG_APPLY_PATCH,
            Self::PastePatch => ids::CONTEXT_SLUG_PASTE_PATCH,
            Self::StartPullRequest => ids::CONTEXT_SLUG_START_PULL_REQUEST,
            Self::CreatePatch => ids::CONTEXT_SLUG_CREATE_PATCH,
            Self::InspectWorktree => ids::CONTEXT_SLUG_INSPECT_WORKTREE,
            Self::OpenWorktreeTab => ids::CONTEXT_SLUG_OPEN_WORKTREE_TAB,
            Self::RemoveWorktree => ids::CONTEXT_SLUG_REMOVE_WORKTREE,
            Self::RemoveWorktreeWithBranch => ids::CONTEXT_SLUG_REMOVE_WORKTREE_WITH_BRANCH,
            Self::StageFile => ids::CONTEXT_SLUG_STAGE_FILE,
            Self::UnstageFile => ids::CONTEXT_SLUG_UNSTAGE_FILE,
            Self::IgnoreFile => ids::CONTEXT_SLUG_IGNORE_FILE,
            Self::OpenSettings => ids::CONTEXT_SLUG_OPEN_SETTINGS,
            Self::OpenRelease => ids::CONTEXT_SLUG_OPEN_RELEASE,
            Self::ManageWorktrees => ids::CONTEXT_SLUG_MANAGE_WORKTREES,
            Self::RefreshSubmodules => ids::CONTEXT_SLUG_REFRESH_SUBMODULES,
        }
    }

    pub fn shortcut_id(self) -> Option<&'static str> {
        match self {
            Self::StageFile => Some(STAGE_SELECTED_ID),
            Self::UnstageFile => Some(UNSTAGE_SELECTED_ID),
            _ => None,
        }
    }

    pub fn danger(self) -> bool {
        self.destructive() || self == Self::PurgeHistory
    }

    pub fn destructive(self) -> bool {
        matches!(
            self,
            Self::Delete
                | Self::DeleteTag
                | Self::ResetHard
                | Self::DropCommit
                | Self::Revert
                | Self::DropStash
        )
    }

    fn warning(self) -> Option<&'static str> {
        match self {
            Self::Delete => Some(copy::CONFIRM_WARNING_DELETE_BRANCH),
            Self::DeleteTag => Some(copy::CONFIRM_WARNING_DELETE_TAG),
            Self::ResetHard => Some(copy::CONFIRM_WARNING_RESET_HARD),
            Self::DropCommit => Some(copy::CONFIRM_WARNING_DROP_COMMIT),
            Self::Revert => Some(copy::CONFIRM_WARNING_REVERT),
            Self::DropStash => Some(copy::CONFIRM_WARNING_DROP_STASH),
            Self::Checkout
            | Self::CheckoutCommit
            | Self::Merge
            | Self::Rebase
            | Self::Rename
            | Self::SetUpstream
            | Self::Push
            | Self::Pull
            | Self::CreateTag
            | Self::CreateAnnotatedTag
            | Self::CreateWorktree
            | Self::EditMessage
            | Self::MoveDown
            | Self::CreateBranch
            | Self::CopyName
            | Self::CopySha
            | Self::ResetSoft
            | Self::ResetMixed
            | Self::ApplyStash
            | Self::PopStash
            | Self::OpenDiff
            | Self::CopyPath
            | Self::OpenDefault
            | Self::RevealFile
            | Self::PurgeHistory
            | Self::OpenIssue
            | Self::StartWork
            | Self::CopyKey
            | Self::SelectCommit
            | Self::CherryPick
            | Self::RebaseFromHere
            | Self::CompareWorkdir
            | Self::ApplyPatch
            | Self::PastePatch
            | Self::StartPullRequest
            | Self::CreatePatch
            | Self::InspectWorktree
            | Self::OpenWorktreeTab
            | Self::RemoveWorktree
            | Self::RemoveWorktreeWithBranch
            | Self::StageFile
            | Self::UnstageFile
            | Self::IgnoreFile
            | Self::OpenSettings
            | Self::OpenRelease
            | Self::ManageWorktrees
            | Self::RefreshSubmodules => None,
        }
    }

    fn prompt_stages(self) -> &'static [&'static str] {
        match self {
            Self::Rename => RENAME_STAGES,
            Self::CreateBranch => BRANCH_STAGES,
            Self::CreateTag => TAG_STAGES,
            Self::CreateAnnotatedTag => ANNOTATED_TAG_STAGES,
            Self::CreateWorktree => WORKTREE_STAGES,
            Self::EditMessage => EDIT_MESSAGE_STAGES,
            Self::SetUpstream => UPSTREAM_STAGES,
            Self::PastePatch => PATCH_STAGES,
            _ => NAME_STAGES,
        }
    }

    fn job(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Checkout | Self::CheckoutCommit => {
                Some((copy::JOB_CONTEXT_CHECKOUT, copy::CHECKOUT_FAILED))
            }
            Self::Rename => Some((copy::JOB_CONTEXT_RENAME, copy::RENAME_FAILED)),
            Self::Delete | Self::DeleteTag => Some((copy::JOB_CONTEXT_DELETE, copy::DELETE_FAILED)),
            Self::SetUpstream => Some((copy::JOB_CONTEXT_UPSTREAM, copy::UPSTREAM_FAILED)),
            Self::CreateTag | Self::CreateAnnotatedTag => {
                Some((copy::JOB_CONTEXT_TAG, copy::TAG_FAILED))
            }
            Self::CreateWorktree => Some((copy::JOB_CONTEXT_WORKTREE, copy::WORKTREE_ADD_FAILED)),
            Self::EditMessage | Self::DropCommit | Self::MoveDown => {
                Some((copy::JOB_CONTEXT_HISTORY_EDIT, copy::HISTORY_EDIT_FAILED))
            }
            Self::CreateBranch => Some((copy::JOB_CONTEXT_BRANCH, copy::BRANCH_FAILED)),
            Self::Revert => Some((copy::JOB_CONTEXT_REVERT, copy::REVERT_FAILED)),
            Self::ResetSoft | Self::ResetMixed | Self::ResetHard => {
                Some((copy::JOB_CONTEXT_RESET, copy::RESET_FAILED))
            }
            Self::Merge => Some((copy::JOB_MERGING, copy::MERGE_FAILED)),
            Self::PastePatch => Some((copy::JOB_APPLYING_PATCH, copy::PATCH_APPLY_FAILED)),
            Self::Rebase
            | Self::ApplyStash
            | Self::PopStash
            | Self::DropStash
            | Self::Push
            | Self::Pull
            | Self::CopyName
            | Self::CopySha
            | Self::OpenDiff
            | Self::CopyPath
            | Self::OpenDefault
            | Self::RevealFile
            | Self::PurgeHistory
            | Self::OpenIssue
            | Self::StartWork
            | Self::CopyKey
            | Self::SelectCommit
            | Self::RebaseFromHere
            | Self::CompareWorkdir
            | Self::CherryPick
            | Self::ApplyPatch
            | Self::StartPullRequest
            | Self::CreatePatch
            | Self::InspectWorktree
            | Self::OpenWorktreeTab
            | Self::RemoveWorktree
            | Self::RemoveWorktreeWithBranch
            | Self::StageFile
            | Self::UnstageFile
            | Self::IgnoreFile
            | Self::OpenSettings
            | Self::OpenRelease
            | Self::ManageWorktrees
            | Self::RefreshSubmodules => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextItem {
    pub command: ContextCommand,
    pub enabled: bool,
    pub reason: Option<&'static str>,
    pub separated: bool,
}

#[derive(Debug, Clone)]
pub enum ContextEffect {
    Plan(OperationPlan),
    Copy(String),
    OpenFile(usize),
    Rebase { upstream: String, head: String },
    SelectCommit(String),
    CompareWithWorkdir(String),
    ApplyPatch,
    StartPullRequest { remote_ref_name: String, expected_oid: String },
    CreatePatch(String),
    Run(CommandKind),
    SelectWorkingFile { path: String, group: WorkingGroup },
    OpenWorkingFile(String),
    RevealWorkingFile(String),
    PurgeFromHistory(String),
    InspectWorktree(String),
    OpenWorktreeTab(usize),
    RemoveWorktree { index: usize, with_branch: bool },
    ToggleWorkingFile { path: String, group: WorkingGroup },
    IgnoreWorkingFile { path: String, group: WorkingGroup },
    Issue(IssueTarget, fn(usize) -> IssuesAction),
    Surface(RepositorySurface),
    Management(ManagementAction),
}

fn item(command: ContextCommand, enabled: bool) -> ContextItem {
    ContextItem { command, enabled, reason: None, separated: false }
}

fn gated(command: ContextCommand, reason: Option<&'static str>) -> ContextItem {
    ContextItem { command, enabled: reason.is_none(), reason, separated: false }
}

fn needs(condition: bool, reason: &'static str) -> Option<&'static str> {
    (!condition).then_some(reason)
}

fn split(item: ContextItem) -> ContextItem {
    ContextItem { separated: true, ..item }
}

fn tip_items(headed: Option<&'static str>, worktree: bool) -> Vec<ContextItem> {
    use ContextCommand as C;
    let create = split(item(C::CreateBranch, true));
    let worktree = worktree.then(|| item(C::CreateWorktree, true));
    [create]
        .into_iter()
        .chain(worktree)
        .chain([
            gated(C::ResetSoft, headed),
            gated(C::ResetMixed, headed),
            gated(C::ResetHard, headed),
            split(item(C::CreateTag, true)),
            item(C::CreateAnnotatedTag, true),
            split(item(C::CopyName, true)),
            item(C::CopySha, true),
        ])
        .collect()
}

fn headed(head: Option<&BranchRef>) -> Option<&'static str> {
    needs(head.is_some(), copy::MENU_REASON_NO_CURRENT_BRANCH)
}

struct CommitGating<'a> {
    parents: usize,
    head: Option<&'a BranchRef>,
    inspection: &'a Inspection<ContextTargetState>,
}

impl CommitGating<'_> {
    fn headed(&self) -> Option<&'static str> {
        headed(self.head)
    }

    fn rewritable(&self) -> Option<&'static str> {
        self.headed().or(self
            .inspection
            .check(|state| needs(state.rewrite_reachable, copy::MENU_REASON_OUTSIDE_HEAD)))
    }

    fn linear(&self) -> Option<&'static str> {
        self.rewritable()
            .or(needs(self.parents == SINGLE_PARENT_COUNT, copy::MENU_REASON_NOT_LINEAR))
    }

    fn reason(&self, command: ContextCommand) -> Option<&'static str> {
        use ContextCommand as C;
        match command {
            C::ResetSoft | C::ResetMixed | C::ResetHard => self.headed(),
            C::EditMessage => self.rewritable().or(self
                .inspection
                .check(|state| needs(state.has_parent, copy::MENU_REASON_ROOT_COMMIT))),
            C::CherryPick => {
                needs(self.parents <= SINGLE_PARENT_COUNT, copy::MENU_REASON_MERGE_COMMIT)
            }
            C::Revert => needs(self.parents > ROOT_PARENT_COUNT, copy::MENU_REASON_ROOT_COMMIT),
            C::DropCommit => self.linear(),
            C::MoveDown => self.linear().or(self.inspection.check(|state| {
                needs(state.has_older_neighbor, copy::MENU_REASON_NO_OLDER_NEIGHBOR)
            })),
            C::RebaseFromHere => self.headed().or(self
                .inspection
                .check(|state| needs(!state.replay_blocked, copy::MENU_REASON_MERGE_IN_RANGE))),
            _ => None,
        }
    }
}

pub fn items(target: &ContextTarget, head: Option<&BranchRef>) -> Vec<ContextItem> {
    use ContextCommand as C;
    match target {
        ContextTarget::Branch(branch, rebase) => {
            let elsewhere = needs(!branch.is_head, copy::MENU_REASON_CURRENT_BRANCH);
            let headed = headed(head);
            let replayable = rebase.check(|availability| match availability {
                RebaseAvailability::Available => None,
                RebaseAvailability::BlockedByMergeCommit { .. } => {
                    Some(copy::MENU_REASON_MERGE_IN_RANGE)
                }
            });
            let current = needs(branch.is_head, copy::MENU_REASON_NOT_CURRENT_BRANCH);
            vec![
                gated(C::Checkout, elsewhere),
                gated(C::Merge, elsewhere.or(headed)),
                gated(C::Rebase, elsewhere.or(headed).or(replayable)),
                split(item(C::Rename, true)),
                gated(C::Delete, elsewhere),
                item(C::SetUpstream, true),
                split(gated(C::Push, current)),
                gated(C::Pull, current),
            ]
            .into_iter()
            .chain(tip_items(headed, true))
            .collect()
        }
        ContextTarget::Remote(_) => [item(C::Checkout, true), item(C::StartPullRequest, true)]
            .into_iter()
            .chain(tip_items(headed(head), false))
            .collect(),
        ContextTarget::Tag(_) => vec![item(C::DeleteTag, true), split(item(C::CopyName, true))],
        ContextTarget::Stash(_) => {
            vec![item(C::ApplyStash, true), item(C::PopStash, true), item(C::DropStash, true)]
        }
        ContextTarget::File { .. } => vec![item(C::OpenDiff, true), item(C::CopyPath, true)],
        ContextTarget::Issue(_) => {
            vec![item(C::OpenIssue, true), item(C::StartWork, true), split(item(C::CopyKey, true))]
        }
        ContextTarget::Commit { parent_labels, inspection, remote_branch, .. } => {
            let gating = CommitGating { parents: parent_labels.len(), head, inspection };
            let gate = |command| gated(command, gating.reason(command));
            vec![
                item(C::SelectCommit, true),
                item(C::CopySha, true),
                split(item(C::CreateBranch, true)),
                item(C::CheckoutCommit, true),
                item(C::CreateWorktree, true),
                gate(C::ResetSoft),
                gate(C::ResetMixed),
                gate(C::ResetHard),
                split(gate(C::EditMessage)),
                gate(C::CherryPick),
                gate(C::Revert),
                gate(C::DropCommit),
                gate(C::MoveDown),
                gate(C::RebaseFromHere),
                gated(
                    C::StartPullRequest,
                    needs(remote_branch.is_some(), copy::MENU_REASON_NO_REMOTE_BRANCH),
                ),
                item(C::ApplyPatch, true),
                item(C::PastePatch, true),
                item(C::CreatePatch, true),
                split(item(C::CompareWorkdir, true)),
                item(C::CreateTag, true),
                item(C::CreateAnnotatedTag, true),
            ]
        }
        ContextTarget::WorkingFile { group, .. } => {
            let stage = if *group == WorkingGroup::Staged { C::UnstageFile } else { C::StageFile };
            let ignorable = group.edits_source();
            let open_default = ContextItem { separated: !ignorable, ..item(C::OpenDefault, true) };
            [
                item(C::OpenDiff, true),
                item(C::CopyPath, true),
                item(C::PurgeHistory, true),
                item(stage, true),
            ]
            .into_iter()
            .chain(ignorable.then(|| split(item(C::IgnoreFile, true))))
            .chain([open_default, item(C::RevealFile, true)])
            .collect()
        }
        ContextTarget::Header { tags, .. } => {
            let release = match tags {
                Some(count) => needs(*count >= RELEASE_MINIMUM_TAGS, copy::RELEASE_NO_TAGS),
                None => Some(copy::RELEASE_TAGS_UNAVAILABLE),
            };
            vec![
                item(C::OpenSettings, true),
                gated(C::OpenRelease, release),
                item(C::ManageWorktrees, true),
                item(C::RefreshSubmodules, true),
            ]
        }
        ContextTarget::Worktree { has_branch, locked, current, .. } => {
            let removable = needs(!*current && !*locked, copy::MENU_REASON_WORKTREE_REMOVAL);
            vec![
                item(C::InspectWorktree, true),
                item(C::OpenWorktreeTab, true),
                split(gated(C::RemoveWorktree, removable)),
                gated(
                    C::RemoveWorktreeWithBranch,
                    removable.or(needs(*has_branch, copy::MENU_REASON_WORKTREE_NO_BRANCH)),
                ),
            ]
        }
    }
}

pub fn apply_patch_plan(patch_text: String) -> OperationPlan {
    OperationPlan {
        operations: vec![MutationOperation::ApplyPatch {
            request: PatchApplyRequest { patch_text },
        }],
        job: copy::JOB_APPLYING_PATCH,
        failure: copy::PATCH_APPLY_FAILED,
    }
}

fn stash_effect(plan: ManagementPlan) -> ContextEffect {
    ContextEffect::Plan(OperationPlan {
        operations: vec![plan.operation],
        job: plan.job,
        failure: plan.failure,
    })
}

fn operation_plan(
    command: ContextCommand,
    operation: MutationOperation,
) -> Result<OperationPlan, OperationRefusal> {
    let (job, failure) = command.job().ok_or(OperationRefusal::ActionUnsupported)?;
    Ok(OperationPlan { operations: vec![operation], job, failure })
}

fn plan(
    command: ContextCommand,
    operation: MutationOperation,
) -> Result<ContextEffect, OperationRefusal> {
    operation_plan(command, operation).map(ContextEffect::Plan)
}

fn reset(
    command: ContextCommand,
    sha: &str,
    head: Option<&BranchRef>,
    mode: ResetMode,
) -> Result<ContextEffect, OperationRefusal> {
    let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
    plan(
        command,
        MutationOperation::ResetBranch {
            request: ResetRequest {
                branch_name: head.name.clone(),
                target_oid: sha.to_owned(),
                target_expression: None,
                mode,
            },
        },
    )
}

pub fn effect(
    target: &ContextTarget,
    command: ContextCommand,
    head: Option<&BranchRef>,
) -> Result<ContextEffect, OperationRefusal> {
    effect_on_mainline(target, command, head, FIRST_MAINLINE_PARENT)
}

fn effect_on_mainline(
    target: &ContextTarget,
    command: ContextCommand,
    head: Option<&BranchRef>,
    mainline: u32,
) -> Result<ContextEffect, OperationRefusal> {
    use ContextCommand as C;
    match (target, command) {
        (ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch), C::Checkout) => plan(
            command,
            MutationOperation::Checkout {
                request: CheckoutRequest { target: branch.name.clone() },
            },
        ),
        (ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch), C::CopyName) => {
            Ok(ContextEffect::Copy(branch.name.clone()))
        }
        (ContextTarget::Tag(name), C::CopyName) => Ok(ContextEffect::Copy(name.clone())),
        (ContextTarget::File { index, .. }, C::OpenDiff) => Ok(ContextEffect::OpenFile(*index)),
        (ContextTarget::Issue(target), C::OpenIssue) => {
            Ok(ContextEffect::Issue(target.clone(), IssuesAction::OpenIssue))
        }
        (ContextTarget::Issue(target), C::StartWork) => {
            Ok(ContextEffect::Issue(target.clone(), IssuesAction::StartWork))
        }
        (ContextTarget::Issue(target), C::CopyKey) => {
            Ok(ContextEffect::Copy(target.issue_id.clone()))
        }
        (ContextTarget::File { path, .. }, C::CopyPath) => Ok(ContextEffect::Copy(path.clone())),
        (ContextTarget::Branch(branch, _), C::Merge) => {
            head.ok_or(OperationRefusal::NoCurrentBranch)?;
            plan(
                command,
                MutationOperation::StartMerge {
                    revision: branch.name.clone(),
                    no_ff: false,
                    message: None,
                    cleanup: false,
                },
            )
        }
        (ContextTarget::Branch(branch, _), C::Rebase) => {
            let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
            Ok(ContextEffect::Rebase {
                upstream: branch.target_sha.clone(),
                head: head.target_sha.clone(),
            })
        }
        (ContextTarget::Branch(branch, _), C::Delete) => plan(
            command,
            MutationOperation::DeleteBranch {
                request: BranchDeleteRequest {
                    branch_name: branch.name.clone(),
                    force: false,
                    expected_tip_oid: Some(branch.target_sha.clone()),
                },
            },
        ),
        (ContextTarget::Branch(_, _), C::Push) => Ok(ContextEffect::Run(CommandKind::Push)),
        (ContextTarget::Branch(_, _), C::Pull) => Ok(ContextEffect::Run(CommandKind::Pull)),
        (ContextTarget::Tag(name), C::DeleteTag) => {
            plan(command, MutationOperation::DeleteTag { name: name.clone() })
        }
        (ContextTarget::Stash(entry), C::ApplyStash) => Ok(stash_effect(apply_stash_plan(entry))),
        (ContextTarget::Stash(entry), C::PopStash) => Ok(stash_effect(pop_stash_plan(entry))),
        (ContextTarget::Stash(entry), C::DropStash) => Ok(stash_effect(drop_stash_plan(entry))),
        (ContextTarget::WorkingFile { path, group }, C::OpenDiff) => {
            Ok(ContextEffect::SelectWorkingFile { path: path.clone(), group: *group })
        }
        (ContextTarget::WorkingFile { path, .. }, C::CopyPath) => {
            Ok(ContextEffect::Copy(path.clone()))
        }
        (ContextTarget::WorkingFile { path, .. }, C::OpenDefault) => {
            Ok(ContextEffect::OpenWorkingFile(path.clone()))
        }
        (ContextTarget::WorkingFile { path, .. }, C::RevealFile) => {
            Ok(ContextEffect::RevealWorkingFile(path.clone()))
        }
        (ContextTarget::WorkingFile { path, .. }, C::PurgeHistory) => {
            Ok(ContextEffect::PurgeFromHistory(path.clone()))
        }
        (ContextTarget::WorkingFile { path, group }, C::StageFile | C::UnstageFile) => {
            Ok(ContextEffect::ToggleWorkingFile { path: path.clone(), group: *group })
        }
        (ContextTarget::WorkingFile { path, group }, C::IgnoreFile) => {
            Ok(ContextEffect::IgnoreWorkingFile { path: path.clone(), group: *group })
        }
        (ContextTarget::Worktree { path, .. }, C::InspectWorktree) => {
            Ok(ContextEffect::InspectWorktree(path.clone()))
        }
        (ContextTarget::Worktree { index, .. }, C::OpenWorktreeTab) => {
            Ok(ContextEffect::OpenWorktreeTab(*index))
        }
        (ContextTarget::Worktree { index, .. }, C::RemoveWorktree) => {
            Ok(ContextEffect::RemoveWorktree { index: *index, with_branch: false })
        }
        (ContextTarget::Worktree { index, .. }, C::RemoveWorktreeWithBranch) => {
            Ok(ContextEffect::RemoveWorktree { index: *index, with_branch: true })
        }
        (ContextTarget::Header { .. }, C::OpenSettings) => {
            Ok(ContextEffect::Surface(RepositorySurface::Settings))
        }
        (ContextTarget::Header { .. }, C::OpenRelease) => {
            Ok(ContextEffect::Surface(RepositorySurface::Releases))
        }
        (ContextTarget::Header { .. }, C::ManageWorktrees) => {
            Ok(ContextEffect::Surface(RepositorySurface::Worktrees))
        }
        (ContextTarget::Header { .. }, C::RefreshSubmodules) => {
            Ok(ContextEffect::Management(ManagementAction::RefreshSubmodules))
        }
        (ContextTarget::Commit { sha, .. }, C::CheckoutCommit) => {
            plan(command, MutationOperation::CheckoutCommit { commit_oid: sha.clone() })
        }
        (_, C::CopySha) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            Ok(ContextEffect::Copy(oid.to_owned()))
        }
        (ContextTarget::Commit { sha, .. }, C::SelectCommit) => {
            Ok(ContextEffect::SelectCommit(sha.clone()))
        }
        (ContextTarget::Commit { sha, .. }, C::CompareWorkdir) => {
            Ok(ContextEffect::CompareWithWorkdir(sha.clone()))
        }
        (ContextTarget::Commit { .. }, C::ApplyPatch) => Ok(ContextEffect::ApplyPatch),
        (ContextTarget::Commit { sha, remote_branch, .. }, C::StartPullRequest) => {
            let remote_ref_name =
                remote_branch.clone().ok_or(OperationRefusal::ActionUnsupported)?;
            Ok(ContextEffect::StartPullRequest { remote_ref_name, expected_oid: sha.clone() })
        }
        (ContextTarget::Remote(branch), C::StartPullRequest) => {
            Ok(ContextEffect::StartPullRequest {
                remote_ref_name: branch.full_name.clone(),
                expected_oid: branch.target_sha.clone(),
            })
        }
        (ContextTarget::Commit { sha, .. }, C::CreatePatch) => {
            Ok(ContextEffect::CreatePatch(sha.clone()))
        }
        (ContextTarget::Commit { sha, .. }, C::RebaseFromHere) => {
            let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
            Ok(ContextEffect::Rebase { upstream: sha.clone(), head: head.target_sha.clone() })
        }
        (ContextTarget::Commit { sha, parent_labels, .. }, C::CherryPick) => {
            if parent_labels.len() > SINGLE_PARENT_COUNT {
                return Err(OperationRefusal::ActionUnsupported);
            }
            Ok(ContextEffect::Plan(cherry_pick_plan(sha)))
        }
        (ContextTarget::Commit { sha, .. }, C::DropCommit) => plan(
            command,
            MutationOperation::HistoryEdit { edit: HistoryEdit::Drop { commit_oid: sha.clone() } },
        ),
        (ContextTarget::Commit { sha, .. }, C::MoveDown) => plan(
            command,
            MutationOperation::HistoryEdit {
                edit: HistoryEdit::Move {
                    commit_oid: sha.clone(),
                    direction: CommitMoveDirection::Older,
                },
            },
        ),
        (ContextTarget::Commit { sha, parent_labels, .. }, C::Revert) => {
            if parent_labels.is_empty() {
                return Err(OperationRefusal::RootCommit);
            }
            plan(
                command,
                MutationOperation::RevertCommit {
                    request: RevertRequest {
                        commit_oid: sha.clone(),
                        mainline_parent_index: (parent_labels.len() > MERGE_PARENT_COUNT)
                            .then_some(mainline),
                    },
                },
            )
        }
        (_, C::ResetSoft | C::ResetMixed | C::ResetHard) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            let mode = match command {
                C::ResetSoft => ResetMode::Soft,
                C::ResetMixed => ResetMode::Mixed,
                _ => ResetMode::Hard,
            };
            reset(command, oid, head, mode)
        }
        _ => Err(OperationRefusal::ActionUnsupported),
    }
}

fn tip_oid(target: &ContextTarget) -> Option<&str> {
    match target {
        ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch) => {
            Some(&branch.target_sha)
        }
        ContextTarget::Commit { sha, .. } => Some(sha),
        _ => None,
    }
}

fn full_message(summary: &str, body: Option<&str>) -> String {
    match body.map(str::trim).filter(|body| !body.is_empty()) {
        Some(body) => format!("{summary}{MESSAGE_BODY_SEPARATOR}{body}"),
        None => summary.to_owned(),
    }
}

pub fn submit(
    target: &ContextTarget,
    command: ContextCommand,
    answers: &[String],
) -> Result<OperationPlan, OperationRefusal> {
    use ContextCommand as C;
    if command == C::PastePatch {
        return answers.first().cloned().map(apply_patch_plan).ok_or(OperationRefusal::EmptyPatch);
    }
    let name = answers.first().map(|answer| answer.trim()).filter(|answer| !answer.is_empty());
    let name = name.ok_or(OperationRefusal::EmptyName)?;
    let second = answers.get(1).map(|answer| answer.trim()).filter(|answer| !answer.is_empty());
    let operation = match (target, command) {
        (ContextTarget::Branch(branch, _), C::Rename) => MutationOperation::RenameBranch {
            request: BranchRenameRequest {
                current_name: branch.name.clone(),
                new_name: name.to_owned(),
            },
        },
        (ContextTarget::Branch(branch, _), C::SetUpstream) => {
            MutationOperation::SetBranchUpstream {
                request: BranchUpstreamRequest {
                    branch_name: branch.name.clone(),
                    upstream_ref: name.to_owned(),
                },
            }
        }
        (_, C::CreateTag) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            MutationOperation::CreateTag {
                request: TagCreateRequest {
                    tag_name: name.to_owned(),
                    target_oid: oid.to_owned(),
                    annotation: None,
                    sign: false,
                },
            }
        }
        (_, C::CreateAnnotatedTag) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            let message = second.ok_or(OperationRefusal::EmptyName)?;
            MutationOperation::CreateTag {
                request: TagCreateRequest {
                    tag_name: name.to_owned(),
                    target_oid: oid.to_owned(),
                    annotation: Some(TagAnnotation { message: message.to_owned() }),
                    sign: false,
                },
            }
        }
        (_, C::CreateWorktree) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            let path = second.ok_or(OperationRefusal::EmptyName)?;
            MutationOperation::AddDetachedWorktree {
                name: name.to_owned(),
                worktree_path: path.to_owned(),
                commit_oid: oid.to_owned(),
                placement: WorktreePlacement::UserChosenPath,
            }
        }
        (ContextTarget::Commit { sha, .. }, C::EditMessage) => MutationOperation::HistoryEdit {
            edit: HistoryEdit::Reword { commit_oid: sha.clone(), message: name.to_owned() },
        },
        (_, C::CreateBranch) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            MutationOperation::CreateBranch {
                request: BranchCreateRequest {
                    branch_name: name.to_owned(),
                    start_point: oid.to_owned(),
                },
            }
        }
        _ => return Err(OperationRefusal::ActionUnsupported),
    };
    operation_plan(command, operation)
}

#[derive(Debug, Clone)]
struct Prompt {
    command: ContextCommand,
    answers: Vec<String>,
    text: Option<String>,
}

#[derive(Debug, Clone)]
struct Open {
    target: ContextTarget,
    confirm: Option<Confirmation>,
    choosing_mainline: bool,
    prompt: Option<Prompt>,
    highlight: MenuHighlight,
}

#[derive(Debug, Clone, Copy)]
struct Confirmation {
    command: ContextCommand,
    mainline: u32,
}

#[derive(Debug, Default)]
pub struct ContextMenu {
    open: Option<Open>,
    generation: u64,
}

fn initial_text(target: &ContextTarget, command: ContextCommand, stage: usize) -> Option<String> {
    match (target, command, stage) {
        (ContextTarget::Branch(branch, _), ContextCommand::Rename, 0) => Some(branch.name.clone()),
        (ContextTarget::Branch(branch, _), ContextCommand::SetUpstream, 0) => {
            branch.upstream.clone()
        }
        (ContextTarget::Commit { summary, body, .. }, ContextCommand::EditMessage, 0) => {
            Some(full_message(summary, body.as_deref()))
        }
        _ => None,
    }
}

fn is_merge(target: &ContextTarget) -> bool {
    matches!(target, ContextTarget::Commit { parent_labels, .. } if parent_labels.len() > MERGE_PARENT_COUNT)
}

fn subject(target: &ContextTarget) -> String {
    match target {
        ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch) => branch.name.clone(),
        ContextTarget::Tag(name) => name.clone(),
        ContextTarget::Stash(entry) => entry.message.clone(),
        ContextTarget::Commit { sha, summary, .. } => {
            copy::confirm_commit_subject(&short_oid(sha), summary)
        }
        ContextTarget::WorkingFile { path, .. }
        | ContextTarget::File { path, .. }
        | ContextTarget::Worktree { path, .. } => path.clone(),
        ContextTarget::Issue(target) => target.issue_id.clone(),
        ContextTarget::Header { name, .. } => name.clone(),
    }
}

impl ContextMenu {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn live_target(&mut self, generation: u64) -> Option<&mut ContextTarget> {
        let open = self.open.as_mut().filter(|_| generation == self.generation)?;
        Some(&mut open.target)
    }

    pub fn resolve_commit(&mut self, generation: u64, resolved: Inspection<ContextTargetState>) {
        if let Some(ContextTarget::Commit { inspection, .. }) = self.live_target(generation) {
            *inspection = resolved;
        }
    }

    pub fn resolve_rebase(&mut self, generation: u64, resolved: Inspection<RebaseAvailability>) {
        if let Some(ContextTarget::Branch(_, rebase)) = self.live_target(generation) {
            *rebase = resolved;
        }
    }

    pub fn open(&mut self, target: ContextTarget) {
        self.generation += 1;
        self.open = Some(Open {
            target,
            confirm: None,
            choosing_mainline: false,
            prompt: None,
            highlight: MenuHighlight::default(),
        });
    }

    pub fn highlight(&self) -> Option<usize> {
        self.open.as_ref().and_then(|open| open.highlight.index())
    }

    pub fn seed_highlight(&mut self, enabled: &[bool]) {
        if let Some(open) = self.open.as_mut() {
            open.highlight.seed(enabled);
        }
    }

    pub fn step_highlight(&mut self, step: HighlightStep, enabled: &[bool]) {
        if let Some(open) = self.open.as_mut() {
            open.highlight.step(step, enabled);
        }
    }

    pub fn close(&mut self) {
        self.generation += 1;
        self.open = None;
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn target(&self) -> Option<&ContextTarget> {
        self.open.as_ref().map(|open| &open.target)
    }

    pub fn confirmation(&self) -> Option<ManagementConfirmation> {
        let open = self.open.as_ref()?;
        let confirm = open.confirm?;
        let subject = match (confirm.command, is_merge(&open.target)) {
            (ContextCommand::Revert, true) => {
                copy::confirm_mainline_subject(&subject(&open.target), confirm.mainline)
            }
            _ => subject(&open.target),
        };
        Some(ManagementConfirmation {
            title: confirm.command.label(),
            warning: confirm.command.warning()?,
            confirm: copy::CONFIRM_ACTION,
            subject,
        })
    }

    pub fn mainline_choices(&self) -> Option<&[String]> {
        let open = self.open.as_ref().filter(|open| open.choosing_mainline)?;
        match &open.target {
            ContextTarget::Commit { parent_labels, .. } => Some(parent_labels),
            _ => None,
        }
    }

    pub fn awaiting_input(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.prompt.is_some() || open.confirm.is_some())
    }

    pub fn multiline_prompt(&self) -> bool {
        self.prompt().is_some_and(|(command, _)| {
            matches!(command, ContextCommand::EditMessage | ContextCommand::PastePatch)
        })
    }

    pub fn prompt(&self) -> Option<(ContextCommand, Option<&str>)> {
        let prompt = self.open.as_ref()?.prompt.as_ref()?;
        Some((prompt.command, prompt.text.as_deref()))
    }

    pub fn prompt_label(&self) -> Option<&'static str> {
        let open = self.open.as_ref()?;
        let prompt = open.prompt.as_ref()?;
        prompt.command.prompt_stages().get(prompt.answers.len()).copied()
    }

    pub fn set_prompt_text(&mut self, text: String) {
        if let Some(prompt) = self.open.as_mut().and_then(|open| open.prompt.as_mut()) {
            prompt.text = Some(text);
        }
    }

    pub fn cancel_prompt(&mut self) {
        if self.multiline_prompt() || self.confirmation().is_some() {
            self.close();
        } else if let Some(open) = self.open.as_mut() {
            open.prompt = None;
        }
    }

    pub fn activate(
        &mut self,
        command: ContextCommand,
        head: Option<&BranchRef>,
    ) -> Result<Option<ContextEffect>, OperationRefusal> {
        let Some(open) = self.open.as_mut() else {
            return Ok(None);
        };
        if !command.prompt_stages().is_empty() {
            let text = initial_text(&open.target, command, 0);
            open.prompt = Some(Prompt { command, answers: Vec::new(), text });
            return Ok(None);
        }
        if command == ContextCommand::Revert && is_merge(&open.target) {
            open.choosing_mainline = true;
            open.highlight = MenuHighlight::default();
            return Ok(None);
        }
        if command.destructive() {
            open.confirm = Some(Confirmation { command, mainline: FIRST_MAINLINE_PARENT });
            return Ok(None);
        }
        let outcome = effect(&open.target, command, head)?;
        self.close();
        Ok(Some(outcome))
    }

    pub fn choose_mainline(&mut self, parent: u32) -> Result<(), OperationRefusal> {
        let Some(open) = self.open.as_mut() else {
            return Ok(());
        };
        let ContextTarget::Commit { parent_labels, .. } = &open.target else {
            return Err(OperationRefusal::ActionUnsupported);
        };
        let within =
            usize::try_from(parent).is_ok_and(|index| (1..=parent_labels.len()).contains(&index));
        if !within {
            return Err(OperationRefusal::InvalidMainline);
        }
        open.choosing_mainline = false;
        open.confirm = Some(Confirmation { command: ContextCommand::Revert, mainline: parent });
        Ok(())
    }

    pub fn confirm(
        &mut self,
        head: Option<&BranchRef>,
    ) -> Result<Option<ContextEffect>, OperationRefusal> {
        let Some(open) = self.open.as_mut() else {
            return Ok(None);
        };
        let Some(confirm) = open.confirm else {
            return Ok(None);
        };
        let outcome = effect_on_mainline(&open.target, confirm.command, head, confirm.mainline)?;
        self.close();
        Ok(Some(outcome))
    }

    pub fn submit_prompt(&mut self) -> Result<Option<OperationPlan>, OperationRefusal> {
        let Some(open) = self.open.as_mut() else {
            return Ok(None);
        };
        let Some(prompt) = open.prompt.as_mut() else {
            return Ok(None);
        };
        let command = prompt.command;
        let blank = match command {
            ContextCommand::EditMessage => OperationRefusal::BlankRewordMessage,
            ContextCommand::PastePatch => OperationRefusal::EmptyPatch,
            _ => OperationRefusal::EmptyName,
        };
        let text = prompt.text.as_deref().filter(|text| !text.trim().is_empty()).ok_or(blank)?;
        let answer = if command == ContextCommand::PastePatch {
            text.to_owned()
        } else {
            text.trim().to_owned()
        };
        let mut answers = prompt.answers.clone();
        answers.push(answer);
        if answers.len() < command.prompt_stages().len() {
            prompt.text = initial_text(&open.target, command, answers.len());
            prompt.answers = answers;
            return Ok(None);
        }
        let plan = submit(&open.target, command, &answers)?;
        self.close();
        Ok(Some(plan))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextAction {
    Activate(ContextCommand),
    ChooseMainline(u32),
    Confirm,
    Submit,
    Cancel,
    Dismiss,
    Move(HighlightStep),
}
