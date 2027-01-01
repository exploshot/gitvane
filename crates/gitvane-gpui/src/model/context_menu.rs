use super::RepositoryKind;
use super::WriteAction;
use std::path::{Path, PathBuf};

use shared_types::{
    BranchDeleteRequest, BranchFastForwardRequest, BranchRef, BranchRenameRequest,
    BranchUpstreamRequest, CommitMoveDirection, ContextTargetState, DeleteRemoteBranchRequest,
    DestructiveOperation, HistoryEdit, PatchApplyRequest, PushRefspecRequest, RebaseAvailability,
    ResetMode, ResetRequest, RevertRequest, StashEntry, StashSaveRequest, TagAnnotation,
    TagCreateRequest, Worktree, WorktreeLockRequest,
};
use workspace_runtime::mutations::{MutationOperation, WorktreePlacement};
use workspace_runtime::signing_rows::{SigningKey, SigningRow};

use super::agent_task_draft::TaskBase;
use super::commit_selection::Picks;
use super::consequence::{ConsequenceRead, ConsequenceView};
use super::management::{
    ManagementAction, ManagementConfirmation, ManagementPlan, ManagementTab, apply_stash_plan,
    drop_stash_plan, pop_stash_plan,
};
use super::menu_highlight::{HighlightStep, MenuHighlight};
use super::operations::{OperationPlan, OperationRefusal, cherry_pick_plan};
use super::provider_review::{ReviewLookup, ReviewTarget};
use super::rebase::short_oid;
use super::repository_commands::CommandKind;
use super::working_tree::{StashSelection, WorkingChoice, WorkingGroup};
use super::{
    ARRANGEABLE_SECTIONS, IssueTarget, IssuesAction, RELEASE_MINIMUM_TAGS, RefSectionKind,
    RepositorySurface, SavedAction, SavedKind, SavedRow, SidebarLayout, TAG_REF_PREFIX, ViewMove,
};
use crate::copy;
use crate::element_ids::{EDIT_COMMIT_SLUG, MOVE_BRANCH_SLUG};
use crate::model::AgentFolders;
use crate::model::NoteLine;
use crate::shortcuts::{
    MOVE_COMMIT_DOWN_ID, MOVE_COMMIT_UP_ID, STAGE_SELECTED_ID, UNSTAGE_SELECTED_ID,
};
use ContextCommand as C;
use gitvane_core::new_pull_request::HeadChoice;

const REMOTE_REFERENCE_ROOT: &str = "refs/remotes/";
const REMOTE_NAME_SEPARATOR: &str = "/";
const REMOTE_HEAD_NAME: &str = "HEAD";
const CONFIG_TRUE: &str = "true";
const FIRST_MAINLINE_PARENT: u32 = 1;
const ROOT_PARENT_COUNT: usize = 0;
const MERGE_PARENT_COUNT: usize = 1;
const SINGLE_PARENT_COUNT: usize = 1;
const NAME_STAGES: &[::texts::Text] = &[];
const TAG_STAGES: &[::texts::Text] = &[copy::COMMON_TAG_NAME];
const ANNOTATED_TAG_STAGES: &[::texts::Text] =
    &[copy::COMMON_TAG_NAME, copy::PROMPT_TAG_ANNOTATION];
const WORKTREE_STAGES: &[::texts::Text] = &[copy::PROMPT_WORKTREE_NAME, copy::PROMPT_WORKTREE_PATH];
const COMPARE_STAGES: &[::texts::Text] = &[copy::PROMPT_COMPARE_TARGET];
const EDIT_MESSAGE_STAGES: &[::texts::Text] = &[copy::COMMON_COMMIT_MESSAGE];
const PASTE_PATCH_STAGES: &[::texts::Text] = &[copy::PROMPT_PASTE_PATCH];
const RENAME_STAGES: &[::texts::Text] = &[copy::PROMPT_RENAME];
const UPSTREAM_STAGES: &[::texts::Text] = &[copy::PROMPT_SET_UPSTREAM];

#[derive(Debug, Clone)]
pub enum Inspection<T> {
    Inspecting,
    Failed,
    Ready(T),
}

impl<T> Inspection<T> {
    fn check(&self, check: impl Fn(&T) -> Option<&'static str>) -> Option<&'static str> {
        match self {
            Self::Inspecting => Some(copy::MENU_REASON_INSPECTING.as_str()),
            Self::Failed => Some(copy::MENU_REASON_INSPECT_FAILED.as_str()),
            Self::Ready(value) => check(value),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RefView {
    pub pinned: bool,
    pub hidden: bool,
    pub solo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimaryRef {
    pub id: String,
    pub view: RefView,
}

#[derive(Debug, Clone)]
pub struct BranchContext {
    pub rebase: Inspection<RebaseAvailability>,
    pub upstream: Option<BranchRef>,
    pub has_remote: bool,
    pub view: RefView,
    pub worktree: Option<BranchWorktree>,
    pub tip: Option<TipCommit>,
    pub review: ReviewLookup,
}

#[derive(Debug, Clone)]
pub struct TipCommit {
    pub parent_labels: Vec<String>,
    pub summary: String,
    pub body: Option<String>,
    pub inspection: Inspection<ContextTargetState>,
}

struct Tip<'a> {
    sha: &'a str,
    parent_labels: &'a [String],
    summary: &'a str,
    body: Option<&'a str>,
    inspection: &'a Inspection<ContextTargetState>,
}

fn move_target_is_local(target: &ContextTarget) -> bool {
    matches!(
        tip(target).map(|tip| tip.inspection),
        Some(Inspection::Ready(state)) if state.on_remote == Some(false)
    )
}

fn tip(target: &ContextTarget) -> Option<Tip<'_>> {
    match target {
        ContextTarget::Commit { sha, parent_labels, summary, body, inspection, .. } => {
            Some(Tip { sha, parent_labels, summary, body: body.as_deref(), inspection })
        }
        _ => {
            let (branch, context) = target.ref_context()?;
            let tip = context.tip.as_ref()?;
            Some(Tip {
                sha: &branch.target_sha,
                parent_labels: &tip.parent_labels,
                summary: &tip.summary,
                body: tip.body.as_deref(),
                inspection: &tip.inspection,
            })
        }
    }
}

fn tip_inspection_mut(target: &mut ContextTarget) -> Option<&mut Inspection<ContextTargetState>> {
    match target {
        ContextTarget::Commit { inspection, .. } => Some(inspection),
        _ => Some(&mut target.ref_context_mut()?.tip.as_mut()?.inspection),
    }
}

fn review_head(branch: &BranchRef) -> Option<&str> {
    match branch.remote_name.as_deref() {
        Some(remote) => branch.name.strip_prefix(remote)?.strip_prefix(REMOTE_NAME_SEPARATOR),
        None => Some(&branch.name),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BranchWorktree {
    pub index: usize,
    pub removable: bool,
}

impl BranchContext {
    pub fn inspecting(upstream: Option<BranchRef>, view: RefView) -> Self {
        Self {
            rebase: Inspection::Inspecting,
            upstream,
            has_remote: true,
            view,
            worktree: None,
            tip: None,
            review: ReviewLookup::Absent,
        }
    }

    pub fn with_remote(self, has_remote: bool) -> Self {
        Self { has_remote, ..self }
    }

    pub fn with_worktree(self, worktree: Option<BranchWorktree>) -> Self {
        Self { worktree, ..self }
    }
}

impl ContextTarget {
    pub fn worktree(index: usize, worktree: &Worktree) -> Option<Self> {
        let available = worktree.unavailable_reason.is_none();
        (available || worktree.locked).then(|| Self::Worktree {
            index,
            path: worktree.path.clone(),
            branch: worktree.branch_name.clone().filter(|_| worktree.head_oid.is_some()),
            locked: worktree.locked,
            current: worktree.is_current,
            available,
            terminal: true,
        })
    }

    pub fn offering_terminal(mut self, folders: &AgentFolders) -> Self {
        if let Self::Worktree { path, terminal, .. } = &mut self {
            *terminal = folders.allows_terminal(Path::new(path));
        }
        self
    }

    fn ref_context(&self) -> Option<(&BranchRef, &BranchContext)> {
        match self {
            Self::Branch(branch, context) | Self::Remote(branch, context) => {
                Some((branch, context))
            }
            _ => None,
        }
    }

    pub fn with_tip_from(mut self, tip_for: impl FnOnce(&str) -> Option<TipCommit>) -> Self {
        let tip = self.ref_context().and_then(|(branch, _)| tip_for(&branch.target_sha));
        if let Some(context) = self.ref_context_mut() {
            context.tip = tip;
        }
        self
    }

    pub fn tipped_ref_oid(&self) -> Option<&str> {
        let (branch, context) = self.ref_context()?;
        context.tip.as_ref().map(|_| branch.target_sha.as_str())
    }

    pub fn unmerged_candidates(&self) -> Vec<String> {
        match self {
            Self::Folder {
                deletion: Some(FolderDeletion { branches, unmerged: Inspection::Inspecting, .. }),
                ..
            } => branches.iter().map(|branch| branch.name.clone()).collect(),
            _ => Vec::new(),
        }
    }

    fn ref_context_mut(&mut self) -> Option<&mut BranchContext> {
        match self {
            Self::Branch(_, context) | Self::Remote(_, context) => Some(context),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ContextTarget {
    Branch(BranchRef, BranchContext),
    Remote(BranchRef, BranchContext),
    RemoteTag {
        remote: String,
        tag: String,
        remote_object: String,
        local_object: String,
    },
    RemoteName {
        index: usize,
        name: String,
        url: String,
    },
    Tag(String, Option<String>),
    Stash(StashEntry),
    Commit {
        sha: String,
        parent_labels: Vec<String>,
        summary: String,
        body: Option<String>,
        remote_branch: Option<String>,
        has_remote: bool,
        primary: Option<PrimaryRef>,
        inspection: Inspection<ContextTargetState>,
        picks: Option<Picks>,
    },
    WorkingFile {
        path: String,
        group: WorkingGroup,
        chosen: WorkingChoice,
        stash: StashSelection,
        checkout: PathBuf,
    },
    File {
        index: usize,
        path: String,
    },
    ReviewFile(String),
    DiffLine(NoteLine),
    Issue(IssueTarget),
    Worktree {
        index: usize,
        path: String,
        branch: Option<String>,
        locked: bool,
        current: bool,
        available: bool,
        terminal: bool,
    },
    Sections(SidebarLayout),
    Saved(SavedKind, SavedRow),
    Header {
        tags: Option<usize>,
    },
    Folder {
        prefix: String,
        folders: Vec<String>,
        deletion: Option<FolderDeletion>,
    },
}

#[derive(Debug, Clone)]
pub struct FolderDeletion {
    pub remote: Option<String>,
    pub branches: Vec<BranchRef>,
    pub skipped: usize,
    pub unmerged: Inspection<usize>,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ContextCommand {
        Checkout => (copy::COMMON_CHECKOUT.as_str(), "checkout"),
        CheckoutCommit => (copy::MENU_CHECKOUT_COMMIT.as_str(), "checkout-commit"),
        EditCommit => (copy::MENU_EDIT_COMMIT.as_str(), EDIT_COMMIT_SLUG),
        MoveBranchHere => (copy::MENU_MOVE_BRANCH_HERE.as_str(), MOVE_BRANCH_SLUG),
        Merge => (copy::MENU_MERGE_INTO_CURRENT.as_str(), "merge"),
        MergeFastForwardOnly => (
            copy::MENU_MERGE_FAST_FORWARD_ONLY.as_str(),
            "merge-ff-only",
        ),
        Rebase => (copy::MENU_REBASE_CURRENT_ONTO.as_str(), "rebase"),
        Rename => (copy::COMMON_RENAME_BRANCH.as_str(), "rename"),
        Delete => (copy::MENU_DELETE_BRANCH.as_str(), "delete"),
        DeleteRemote => (copy::MENU_DELETE_REMOTE_BRANCH.as_str(), "delete-remote"),
        DeleteTag => (copy::COMMON_DELETE_TAG.as_str(), "delete-tag"),
        SetUpstream => (copy::MENU_SET_UPSTREAM.as_str(), "set-upstream"),
        Push => (copy::COMMON_PUSH.as_str(), "push"),
        PushTag => (copy::MENU_PUSH_TAG.as_str(), "push-tag"),
        Pull => (copy::COMMON_PULL.as_str(), "pull"),
        CreateTag => (copy::MENU_CREATE_TAG.as_str(), "create-tag"),
        CreateAnnotatedTag => (
            copy::MENU_CREATE_ANNOTATED_TAG.as_str(),
            "create-annotated-tag",
        ),
        CreateWorktree => (copy::MENU_CREATE_WORKTREE.as_str(), "create-worktree"),
        EditMessage => (copy::MENU_EDIT_MESSAGE.as_str(), "edit-message"),
        DropCommit => (copy::MENU_DROP_COMMIT.as_str(), "drop-commit"),
        MoveDown => (copy::COMMON_MOVE_COMMIT_DOWN.as_str(), "move-down"),
        MoveUp => (copy::COMMON_MOVE_COMMIT_UP.as_str(), "move-up"),
        CreateBranch => (copy::MENU_CREATE_BRANCH.as_str(), "create-branch"),
        CopyName => (copy::COMMON_COPY_NAME.as_str(), "copy-name"),
        CopySha => (copy::MENU_COPY_SHA.as_str(), "copy-sha"),
        Revert => (copy::MENU_REVERT.as_str(), "revert"),
        ResetCurrent => (copy::MENU_RESET_CURRENT.as_str(), "reset-current"),
        ResetSoft => (copy::MENU_RESET_SOFT.as_str(), "reset-soft"),
        ResetMixed => (copy::MENU_RESET_MIXED.as_str(), "reset-mixed"),
        ResetHard => (copy::MENU_RESET_HARD.as_str(), "reset-hard"),
        ApplyStash => (copy::COMMON_APPLY_STASH.as_str(), "apply-stash"),
        PopStash => (copy::COMMON_POP_STASH.as_str(), "pop-stash"),
        DropStash => (copy::COMMON_DROP_STASH.as_str(), "drop-stash"),
        OpenDiff => (copy::MENU_OPEN_DIFF.as_str(), "open-diff"),
        CopyPath => (copy::MENU_COPY_PATH.as_str(), "copy-path"),
        OpenDefault => (copy::MENU_OPEN_DEFAULT.as_str(), "open-default"),
        RevealFile => (copy::MENU_REVEAL_FILE.as_str(), "reveal-file"),
        PurgeHistory => (copy::MENU_PURGE_HISTORY.as_str(), "purge-history"),
        OpenIssue => (copy::MENU_OPEN_ISSUE.as_str(), "open-issue"),
        StartWork => (copy::ISSUE_START_WORK.as_str(), "start-work"),
        GiveToAgent => (copy::ISSUE_GIVE_TO_AGENT.as_str(), "give-to-agent"),
        CopyKey => (copy::MENU_COPY_KEY.as_str(), "copy-key"),
        SelectCommit => (copy::MENU_SELECT_COMMIT.as_str(), "select-commit"),
        Bisect => (copy::BISECT_COMMIT_MENU_ACTION.as_str(), "bisect"),
        CiRuns => (copy::CI_COMMIT_MENU_ACTION.as_str(), "ci-runs"),
        Explain => (copy::COMMON_EXPLAIN.as_str(), "explain"),
        CherryPick => (copy::OPS_CHERRY_PICK.as_str(), "cherry-pick"),
        RebaseFromHere => (copy::MENU_REBASE_FROM_HERE.as_str(), "rebase-from-here"),
        CompareWorkdir => (copy::MENU_COMPARE_WORKDIR.as_str(), "compare-workdir"),
        PinToLeft => (copy::MENU_PIN_TO_LEFT.as_str(), "pin-to-left"),
        UnpinFromLeft => (copy::MENU_UNPIN_FROM_LEFT.as_str(), "unpin-from-left"),
        HideRef => (copy::COMMON_HIDE.as_str(), "hide-ref"),
        ShowRef => (copy::COMMON_SHOW_IN_GRAPH.as_str(), "show-ref"),
        SoloRef => (copy::MENU_SOLO_REF.as_str(), "solo-ref"),
        UnsoloRef => (copy::MENU_UNSOLO_REF.as_str(), "unsolo-ref"),
        ApplyPatch => (copy::MENU_APPLY_PATCH.as_str(), "apply-patch"),
        PastePatch => (copy::MENU_PASTE_PATCH.as_str(), "paste-patch"),
        StartPullRequest => (copy::MENU_START_PULL_REQUEST.as_str(), "start-pull-request"),
        ViewPullRequest => (copy::MENU_VIEW_PULL_REQUEST.as_str(), "view-pull-request"),
        ViewPullRequestChanges => (
            copy::MENU_VIEW_PULL_REQUEST_CHANGES.as_str(),
            "view-pull-request-changes",
        ),
        OpenPullRequestInBrowser => (
            copy::MENU_OPEN_PULL_REQUEST_IN_BROWSER.as_str(),
            "open-pull-request-in-browser",
        ),
        CreatePatch => (copy::MENU_CREATE_PATCH.as_str(), "create-patch"),
        InspectWorktree => (copy::MENU_INSPECT_WORKTREE.as_str(), "inspect-worktree"),
        OpenWorktreeTab => (copy::MENU_OPEN_WORKTREE_TAB.as_str(), "open-worktree-tab"),
        OpenWorktreeTerminal => (
            copy::COMMON_OPEN_TERMINAL.as_str(),
            "open-worktree-terminal",
        ),
        RemoveWorktree => (copy::MENU_REMOVE_WORKTREE.as_str(), "remove-worktree"),
        RemoveWorktreeWithBranch => (
            copy::MENU_REMOVE_WORKTREE_WITH_BRANCH.as_str(),
            "remove-worktree-with-branch",
        ),
        LockWorktree => (copy::WORKTREE_LOCK.as_str(), "lock-worktree"),
        UnlockWorktree => (copy::WORKTREE_UNLOCK.as_str(), "unlock-worktree"),
        CompareWorktree => (copy::MENU_COMPARE_WORKTREE.as_str(), "compare-worktree"),
        RunAgentHere => (copy::MENU_RUN_AGENT_HERE.as_str(), "run-agent-here"),
        StageFile => (copy::COMMON_STAGE.as_str(), "stage-file"),
        UnstageFile => (copy::COMMON_UNSTAGE.as_str(), "unstage-file"),
        RestoreFile => (copy::COMMON_RESTORE.as_str(), "restore-file"),
        StashFiles => (copy::MENU_STASH_FILES.as_str(), "stash-files"),
        StashUntrackedFiles => (
            copy::MENU_STASH_UNTRACKED_FILES.as_str(),
            "stash-untracked-files",
        ),
        IgnoreFile => (copy::MENU_IGNORE_FILE.as_str(), "ignore-file"),
        OpenSettings => (copy::COMMON_SETTINGS.as_str(), "open-settings"),
        OpenRelease => (copy::PALETTE_ACTION_RELEASE.as_str(), "open-release"),
        ExpandAllFolders => (copy::COMMON_EXPAND_ALL.as_str(), "expand-all-folders"),
        CollapseAllFolders => (
            copy::COMMON_COLLAPSE_ALL.as_str(),
            "collapse-all-folders",
        ),
        CopyFolderPrefix => (copy::MENU_COPY_FOLDER_PREFIX.as_str(), "copy-folder-prefix"),
        DeleteFolderBranches => (
            copy::MENU_DELETE_FOLDER_BRANCHES.as_str(),
            "delete-folder-branches",
        ),
        DeleteFolderRemoteBranches => (
            copy::MENU_DELETE_FOLDER_REMOTE_BRANCHES.as_str(),
            "delete-folder-remote-branches",
        ),
        FetchRemote => (copy::COMMON_FETCH.as_str(), "fetch-remote"),
        CopyRemoteUrl => (copy::MENU_COPY_REMOTE_URL.as_str(), "copy-remote-url"),
        EditRemote => (copy::COMMON_EDIT_REMOTE.as_str(), "edit-remote"),
        RemoveRemote => (copy::MENU_REMOVE_REMOTE.as_str(), "remove-remote"),
        SavedEdit => (copy::COMMON_EDIT.as_str(), "saved-edit"),
        SavedMoveUp => (copy::MODEL_ACTION_MOVE_UP.as_str(), "saved-move-up"),
        SavedMoveDown => (copy::MODEL_ACTION_MOVE_DOWN.as_str(), "saved-move-down"),
        SavedDelete => (copy::COMMON_DELETE.as_str(), "saved-delete"),
        AddNote => (copy::MENU_ADD_NOTE.as_str(), "add-note"),
        FileNotes => (copy::MENU_FILE_NOTES.as_str(), "file-notes"),
        ToggleSection(kind: RefSectionKind) => (kind.title(), kind.slug()),
    }
    label: &'static str = 0;
    slug: &'static str = 1;
}

impl ContextCommand {
    fn is_review(self) -> bool {
        matches!(
            self,
            Self::ViewPullRequest | Self::ViewPullRequestChanges | Self::OpenPullRequestInBrowser
        )
    }

    pub fn shortcut_id(self) -> Option<&'static str> {
        match self {
            Self::StageFile => Some(STAGE_SELECTED_ID),
            Self::UnstageFile => Some(UNSTAGE_SELECTED_ID),
            Self::MoveDown => Some(MOVE_COMMIT_DOWN_ID),
            Self::MoveUp => Some(MOVE_COMMIT_UP_ID),
            _ => None,
        }
    }

    pub fn danger(self) -> bool {
        (self.destructive() && self != Self::Revert)
            || matches!(self, Self::PurgeHistory | Self::RemoveRemote | Self::SavedDelete)
    }

    pub fn mode_label(self) -> &'static str {
        match self {
            Self::ResetSoft => copy::MENU_RESET_MODE_SOFT.as_str(),
            Self::ResetMixed => copy::MENU_RESET_MODE_MIXED.as_str(),
            Self::ResetHard => copy::MENU_RESET_MODE_HARD.as_str(),
            _ => self.label(),
        }
    }

    pub fn reset_mode(self) -> Option<ResetMode> {
        match self {
            Self::ResetSoft => Some(ResetMode::Soft),
            Self::ResetMixed => Some(ResetMode::Mixed),
            Self::ResetHard => Some(ResetMode::Hard),
            _ => None,
        }
    }

    pub fn destructive(self) -> bool {
        matches!(
            self,
            Self::Delete
                | Self::DeleteRemote
                | Self::DeleteFolderBranches
                | Self::DeleteFolderRemoteBranches
                | Self::DeleteTag
                | Self::ResetHard
                | Self::DropCommit
                | Self::Revert
                | Self::DropStash
                | Self::RestoreFile
        )
    }

    fn warning(self) -> Option<&'static str> {
        match self {
            Self::Delete | Self::DeleteFolderBranches => {
                Some(copy::CONFIRM_WARNING_DELETE_BRANCH.as_str())
            }
            Self::DeleteRemote | Self::DeleteFolderRemoteBranches => {
                Some(copy::CONFIRM_WARNING_DELETE_REMOTE_BRANCH.as_str())
            }
            Self::DeleteTag => Some(copy::CONFIRM_WARNING_DELETE_TAG.as_str()),
            Self::PushTag => Some(copy::CONFIRM_WARNING_PUSH_TAG.as_str()),
            Self::ResetHard => Some(copy::CONFIRM_WARNING_RESET_HARD.as_str()),
            Self::DropCommit => Some(copy::CONFIRM_WARNING_DROP_COMMIT.as_str()),
            Self::CherryPick => Some(copy::CONFIRM_WARNING_CHERRY_PICK.as_str()),
            Self::Revert => Some(copy::CONFIRM_WARNING_REVERT.as_str()),
            Self::DropStash => Some(copy::CONFIRM_WARNING_DROP_STASH.as_str()),
            Self::RestoreFile => Some(copy::CONFIRM_WARNING_RESTORE_FILE.as_str()),
            Self::MoveUp | Self::MoveDown => Some(copy::CONFIRM_WARNING_MOVE_COMMIT.as_str()),
            _ => None,
        }
    }

    fn prompt_stages(self) -> &'static [::texts::Text] {
        match self {
            Self::Rename => RENAME_STAGES,
            Self::CreateTag => TAG_STAGES,
            Self::CreateAnnotatedTag => ANNOTATED_TAG_STAGES,
            Self::CreateWorktree => WORKTREE_STAGES,
            Self::EditMessage => EDIT_MESSAGE_STAGES,
            Self::PastePatch => PASTE_PATCH_STAGES,
            Self::SetUpstream => UPSTREAM_STAGES,
            Self::CompareWorktree => COMPARE_STAGES,
            _ => NAME_STAGES,
        }
    }

    fn job(self) -> Option<(::texts::Text, ::texts::Text)> {
        match self {
            Self::EditCommit => Some((copy::JOB_CONTEXT_CHECKOUT, copy::CHECKOUT_FAILED)),
            Self::MoveBranchHere => Some((copy::JOB_CONTEXT_MOVE_BRANCH, copy::MOVE_BRANCH_FAILED)),
            Self::Rename => Some((copy::JOB_CONTEXT_RENAME, copy::RENAME_FAILED)),
            Self::Delete | Self::DeleteTag => {
                Some((copy::JOB_CONTEXT_DELETE, copy::COMMON_COULD_NOT_DELETE))
            }
            Self::SetUpstream => Some((copy::JOB_CONTEXT_UPSTREAM, copy::UPSTREAM_FAILED)),
            Self::CreateTag | Self::CreateAnnotatedTag => {
                Some((copy::JOB_CONTEXT_TAG, copy::TAG_FAILED))
            }
            Self::CreateWorktree => Some((copy::COMMON_ADDING_WORKTREE, copy::WORKTREE_ADD_FAILED)),
            Self::EditMessage | Self::DropCommit | Self::MoveUp | Self::MoveDown => {
                Some((copy::JOB_CONTEXT_HISTORY_EDIT, copy::HISTORY_EDIT_FAILED))
            }
            Self::Revert => Some((copy::JOB_CONTEXT_REVERT, copy::REVERT_FAILED)),
            Self::ResetSoft | Self::ResetMixed | Self::ResetHard => {
                Some((copy::JOB_CONTEXT_RESET, copy::RESET_FAILED))
            }
            Self::Merge | Self::MergeFastForwardOnly => {
                Some((copy::JOB_MERGING, copy::MERGE_FAILED))
            }
            Self::RestoreFile => Some((copy::JOB_DISCARDING, copy::DISCARD_FAILED)),
            Self::StashFiles | Self::StashUntrackedFiles => {
                Some((copy::JOB_SAVING_STASH, copy::STASH_SAVE_FAILED))
            }
            Self::LockWorktree => Some((copy::JOB_LOCKING_WORKTREE, copy::WORKTREE_LOCK_FAILED)),
            Self::UnlockWorktree => {
                Some((copy::JOB_UNLOCKING_WORKTREE, copy::WORKTREE_UNLOCK_FAILED))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextItem {
    pub command: ContextCommand,
    pub enabled: bool,
    pub reason: Option<&'static str>,
    pub separated: bool,
    pub count: Option<usize>,
    pub checked: bool,
}

impl ContextItem {
    pub fn label(&self) -> String {
        match (self.command, self.count) {
            (C::CherryPick, Some(count)) => copy::menu_cherry_pick(count),
            (C::FileNotes, Some(count)) if count > 0 => copy::menu_file_notes(count),
            (C::DeleteFolderBranches, Some(count)) => copy::menu_delete_folder_branches(count),
            (C::RestoreFile, Some(count)) if count > 1 => copy::menu_discard_files(count),
            (C::CopyPath, Some(count)) if count > 1 => copy::menu_copy_paths(count),
            (C::StashUntrackedFiles, Some(count)) if count > 1 => copy::menu_stash_untracked(count),
            (C::StageFile | C::UnstageFile | C::IgnoreFile | C::StashFiles, Some(count))
                if count > 1 =>
            {
                copy::menu_on_files(self.command.label(), count)
            }
            (C::DeleteFolderRemoteBranches, Some(count)) => {
                copy::menu_delete_folder_remote_branches(count)
            }
            _ => self.command.label().to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ContextEffect {
    Plan(OperationPlan),
    Switch(String),
    Copy(String, ::texts::Text),
    OpenFile(usize),
    Rebase { upstream: String, head: String },
    SelectCommit(String),
    Bisect(String),
    CiRuns(String),
    Explain(String),
    CreateBranchAt(String),
    DeleteLocalBranches(Vec<BranchDeleteRequest>),
    DeleteRemoteBranches(Vec<DeleteRemoteBranchRequest>),
    PushTag { tag: String, request: PushRefspecRequest },
    SetFolders { keys: Vec<String>, collapsed: bool },
    CompareWithWorkdir(String),
    ApplyPatch,
    StartPullRequest { head: HeadChoice, published: Option<(String, String)> },
    OpenReview(ReviewTarget),
    OpenReviewInBrowser(ReviewTarget),
    Pin(Option<String>),
    ToggleHiddenRef(String),
    ToggleSoloRef(String),
    CreatePatch(String),
    Run(CommandKind),
    SelectWorkingFile { path: String, group: WorkingGroup },
    OpenWorkingFile(String),
    RevealWorkingFile(String),
    WorkingPlan { checkout: PathBuf, plan: OperationPlan },
    PurgeFromHistory(String),
    FileNotes { checkout: Option<PathBuf>, path: String },
    AddNote(NoteLine),
    InspectWorktree(String),
    OpenWorktreeTab(usize),
    OpenWorktreeTerminal(String),
    RemoveWorktree { index: usize, with_branch: bool },
    CompareWorktree { path: String, target: String },
    RunAgentOnWorktree(TaskBase),
    ToggleWorkingFile { path: String, group: WorkingGroup },
    IgnoreWorkingFile { path: String, group: WorkingGroup },
    Issue(IssueTarget, fn(usize) -> IssuesAction),
    Surface(RepositorySurface),
    Management(ManagementAction),
    FetchRemote(String),
    RemoveRemote(usize),
    ToggleSection(RefSectionKind),
}

fn push_tag_request(name: &str, remote: &str) -> PushRefspecRequest {
    let tag_ref = format!("{TAG_REF_PREFIX}{name}");
    PushRefspecRequest {
        skip_lfs_push: false,
        expected_local_oid: None,
        remote_name: remote.to_owned(),
        source_branch: tag_ref.clone(),
        destination_branch: tag_ref,
        expected_remote_oid: None,
        expected_address_digest: None,
        no_verify: false,
        lfs_allowed: Vec::new(),
    }
}

pub fn remote_delete_request(branch: &BranchRef) -> Option<DeleteRemoteBranchRequest> {
    let remote_name = branch.remote_name.as_deref()?;
    let branch_name = branch.name.strip_prefix(remote_name)?.strip_prefix(REMOTE_NAME_SEPARATOR)?;
    let deletable =
        !branch_name.is_empty() && branch_name != REMOTE_HEAD_NAME && !branch.target_sha.is_empty();
    deletable.then(|| DeleteRemoteBranchRequest {
        remote_name: remote_name.to_owned(),
        branch_name: branch_name.to_owned(),
        expected_remote_oid: Some(branch.target_sha.clone()),
    })
}

fn needs(condition: bool, reason: &'static str) -> Option<&'static str> {
    (!condition).then_some(reason)
}

fn headed(head: Option<&BranchRef>) -> Option<&'static str> {
    needs(head.is_some(), copy::MENU_REASON_NO_CURRENT_BRANCH.as_str())
}

fn rewritable(
    head: Option<&BranchRef>,
    inspection: &Inspection<ContextTargetState>,
) -> Option<&'static str> {
    headed(head).or(inspection
        .check(|state| needs(state.rewrite_reachable, copy::MENU_REASON_OUTSIDE_HEAD.as_str())))
}

fn linear(
    parents: usize,
    head: Option<&BranchRef>,
    inspection: &Inspection<ContextTargetState>,
) -> Option<&'static str> {
    rewritable(head, inspection)
        .or(needs(parents == SINGLE_PARENT_COUNT, copy::MENU_REASON_NOT_LINEAR.as_str()))
}

type Group = &'static [ContextCommand];

const REF_VIEW_GROUP: Group = &[
    C::HideRef,
    C::ShowRef,
    C::PinToLeft,
    C::UnpinFromLeft,
    C::SoloRef,
    C::UnsoloRef,
    C::CompareWorkdir,
];
const TAG_GROUP: Group = &[C::CreateTag, C::CreateAnnotatedTag];
const COPY_SHA_GROUP: Group = &[C::CopySha];
const TIP_HISTORY_GROUP: Group =
    &[C::EditMessage, C::MoveUp, C::MoveDown, C::Revert, C::DropCommit];
const RESET_MODES: &[ContextCommand] = &[C::ResetSoft, C::ResetMixed, C::ResetHard];
const BRANCH_GROUPS: &[Group] = &[
    &[
        C::SelectCommit,
        C::Checkout,
        C::CreateWorktree,
        C::Merge,
        C::MergeFastForwardOnly,
        C::Rebase,
        C::CopyName,
        C::OpenWorktreeTab,
        C::SetUpstream,
        C::CreateBranch,
        C::ResetCurrent,
    ],
    &[C::Push, C::Pull],
    TIP_HISTORY_GROUP,
    &[
        C::StartPullRequest,
        C::ViewPullRequest,
        C::ViewPullRequestChanges,
        C::OpenPullRequestInBrowser,
        C::ApplyPatch,
        C::PastePatch,
        C::Rename,
        C::RemoveWorktreeWithBranch,
        C::Delete,
    ],
    COPY_SHA_GROUP,
    REF_VIEW_GROUP,
    TAG_GROUP,
];
const REMOTE_GROUPS: &[Group] = &[
    &[C::Checkout, C::CreateWorktree, C::CreateBranch, C::ResetCurrent],
    &[C::CopyName],
    TIP_HISTORY_GROUP,
    &[
        C::StartPullRequest,
        C::ViewPullRequest,
        C::ViewPullRequestChanges,
        C::OpenPullRequestInBrowser,
        C::ApplyPatch,
        C::PastePatch,
        C::DeleteRemote,
    ],
    COPY_SHA_GROUP,
    REF_VIEW_GROUP,
    TAG_GROUP,
];
const COMMIT_GROUPS: &[Group] = &[
    &[C::SelectCommit, C::CopySha],
    &[C::Bisect, C::CiRuns, C::Explain],
    &[
        C::CreateBranch,
        C::CheckoutCommit,
        C::EditCommit,
        C::MoveBranchHere,
        C::CreateWorktree,
        C::ResetSoft,
        C::ResetMixed,
        C::ResetHard,
    ],
    &[
        C::EditMessage,
        C::CherryPick,
        C::Revert,
        C::DropCommit,
        C::MoveUp,
        C::MoveDown,
        C::RebaseFromHere,
        C::ApplyPatch,
        C::PastePatch,
        C::CreatePatch,
    ],
    &[C::StartPullRequest],
    &[C::CompareWorkdir, C::PinToLeft, C::UnpinFromLeft],
    TAG_GROUP,
];
const WORKING_FILE_GROUPS: &[Group] = &[
    &[C::OpenDiff, C::CopyPath, C::FileNotes, C::StageFile, C::UnstageFile, C::RestoreFile],
    &[C::StashFiles, C::StashUntrackedFiles],
    &[C::IgnoreFile, C::OpenDefault, C::RevealFile],
    &[C::PurgeHistory],
];
const FILE_GROUPS: &[&[Group]] = &[&[
    &[C::OpenDiff, C::CopyPath, C::FileNotes],
    &[C::OpenDefault, C::RevealFile],
    &[C::PurgeHistory],
]];
const WORKTREE_GROUPS: &[Group] = &[
    &[
        C::InspectWorktree,
        C::OpenWorktreeTab,
        C::OpenWorktreeTerminal,
        C::CompareWorktree,
        C::RunAgentHere,
    ],
    &[C::LockWorktree, C::UnlockWorktree],
    &[C::RemoveWorktree, C::RemoveWorktreeWithBranch],
];

const SECTION_COMMANDS: [ContextCommand; ARRANGEABLE_SECTIONS.len()] = section_commands();
const SECTION_GROUPS: &[Group] = &[&SECTION_COMMANDS];

const fn section_commands() -> [ContextCommand; ARRANGEABLE_SECTIONS.len()] {
    let mut commands = [C::ToggleSection(ARRANGEABLE_SECTIONS[0]); ARRANGEABLE_SECTIONS.len()];
    let mut index = 0;
    while index < commands.len() {
        commands[index] = C::ToggleSection(ARRANGEABLE_SECTIONS[index]);
        index += 1;
    }
    commands
}

fn section_checked(target: &ContextTarget, command: ContextCommand) -> bool {
    match (target, command) {
        (ContextTarget::Sections(layout), C::ToggleSection(kind)) => layout.is_visible(kind),
        _ => false,
    }
}

fn layout(target: &ContextTarget) -> &'static [&'static [Group]] {
    match target {
        ContextTarget::Branch(..) => &[BRANCH_GROUPS],
        ContextTarget::Remote(..) => &[REMOTE_GROUPS],
        ContextTarget::RemoteTag { .. } => &[&[&[C::DeleteRemote]]],
        ContextTarget::RemoteName { .. } => {
            &[&[&[C::FetchRemote, C::CopyRemoteUrl], &[C::EditRemote, C::RemoveRemote]]]
        }
        ContextTarget::Tag(..) => &[&[&[C::CopyName, C::PushTag], &[C::DeleteTag]]],
        ContextTarget::Stash(_) => &[&[&[C::ApplyStash, C::PopStash, C::DropStash]]],
        ContextTarget::File { .. } => FILE_GROUPS,
        ContextTarget::ReviewFile(_) => &[&[&[C::PurgeHistory]]],
        ContextTarget::DiffLine(_) => &[&[&[C::AddNote]]],
        ContextTarget::Issue(_) => {
            &[&[&[C::OpenIssue, C::StartWork, C::GiveToAgent], &[C::CopyKey]]]
        }
        ContextTarget::Saved(..) => {
            &[&[&[C::SavedEdit, C::SavedMoveUp, C::SavedMoveDown], &[C::SavedDelete]]]
        }
        ContextTarget::Commit { .. } => &[COMMIT_GROUPS],
        ContextTarget::WorkingFile { .. } => &[WORKING_FILE_GROUPS],
        ContextTarget::Header { .. } => &[&[&[C::OpenSettings, C::OpenRelease]]],
        ContextTarget::Sections(_) => &[SECTION_GROUPS],
        ContextTarget::Worktree { .. } => &[WORKTREE_GROUPS],
        ContextTarget::Folder { .. } => &[&[
            &[C::ExpandAllFolders, C::CollapseAllFolders],
            &[C::CopyFolderPrefix],
            &[C::DeleteFolderBranches, C::DeleteFolderRemoteBranches],
        ]],
    }
}

fn hidden(target: &ContextTarget, command: ContextCommand) -> bool {
    match (target, command) {
        (ContextTarget::Tag(_, None), C::PushTag)
        | (ContextTarget::Worktree { terminal: false, .. }, C::OpenWorktreeTerminal) => true,
        (ContextTarget::Worktree { available: false, .. }, command) => {
            !matches!(command, C::UnlockWorktree)
        }
        (ContextTarget::WorkingFile { group, .. }, C::StageFile) => *group == WorkingGroup::Staged,
        (ContextTarget::WorkingFile { group, .. }, C::UnstageFile) => {
            *group != WorkingGroup::Staged
        }
        (ContextTarget::WorkingFile { group, .. }, C::RestoreFile) => {
            *group != WorkingGroup::Unstaged
        }
        (ContextTarget::WorkingFile { group, .. }, C::IgnoreFile) => !group.can_ignore(),
        (ContextTarget::WorkingFile { group, stash, .. }, C::StashFiles) => {
            *group == WorkingGroup::Conflicted || stash.untracked
        }
        (ContextTarget::WorkingFile { group, stash, .. }, C::StashUntrackedFiles) => {
            *group == WorkingGroup::Conflicted || !stash.untracked
        }
        (_, C::PinToLeft) => viewed(target, |view| view.pinned),
        (_, C::UnpinFromLeft) => !viewed(target, |view| view.pinned),
        (_, C::HideRef) => viewed(target, |view| view.hidden),
        (_, C::ShowRef) => !viewed(target, |view| view.hidden),
        (_, C::SoloRef) => viewed(target, |view| view.solo),
        (_, C::UnsoloRef) => !viewed(target, |view| view.solo),
        (
            ContextTarget::Branch(_, BranchContext { worktree, .. }),
            C::OpenWorktreeTab | C::RemoveWorktreeWithBranch,
        ) => worktree.is_none(),
        (ContextTarget::Branch(_, BranchContext { worktree, .. }), C::Delete) => worktree.is_some(),
        _ if command.is_review() => {
            target.ref_context().is_some_and(|(_, context)| context.review == ReviewLookup::Absent)
        }
        (
            _,
            C::EditMessage
            | C::Revert
            | C::DropCommit
            | C::MoveUp
            | C::MoveDown
            | C::ApplyPatch
            | C::PastePatch,
        ) => target.ref_context().is_some_and(|(_, context)| context.tip.is_none()),
        (ContextTarget::Folder { deletion, .. }, C::DeleteFolderBranches) => {
            deletion.as_ref().is_none_or(|deletion| deletion.remote.is_some())
        }
        (ContextTarget::Folder { deletion, .. }, C::DeleteFolderRemoteBranches) => {
            deletion.as_ref().is_none_or(|deletion| deletion.remote.is_none())
        }
        (ContextTarget::Saved(_, row), C::SavedEdit) => !row.editable,
        (ContextTarget::Saved(_, row), C::SavedMoveUp) => !row.can_move_up,
        (ContextTarget::Saved(_, row), C::SavedMoveDown) => !row.can_move_down,
        (ContextTarget::Worktree { locked, .. }, C::LockWorktree) => *locked,
        (ContextTarget::Worktree { locked, .. }, C::UnlockWorktree) => !*locked,
        _ => false,
    }
}

fn blocked(
    target: &ContextTarget,
    command: ContextCommand,
    head: Option<&BranchRef>,
) -> Option<&'static str> {
    match (target, command) {
        (_, C::MoveBranchHere | C::ResetCurrent | C::ResetSoft | C::ResetMixed | C::ResetHard) => {
            headed(head)
        }
        (
            ContextTarget::Branch(branch, context),
            C::Checkout | C::Delete | C::Merge | C::MergeFastForwardOnly | C::Rebase,
        ) => {
            let replayable = context.rebase.check(|availability| match availability {
                RebaseAvailability::Available => None,
                RebaseAvailability::BlockedByMergeCommit { .. } => {
                    Some(copy::MENU_REASON_MERGE_IN_RANGE.as_str())
                }
            });
            let integration = match command {
                C::Merge | C::MergeFastForwardOnly => headed(head),
                C::Rebase => headed(head).or(replayable),
                _ => None,
            };
            needs(!branch.is_head, copy::MENU_REASON_CURRENT_BRANCH.as_str()).or(integration)
        }
        (ContextTarget::Branch(_, BranchContext { worktree, .. }), C::RemoveWorktreeWithBranch) => {
            needs(
                worktree.is_some_and(|linked| linked.removable),
                copy::MENU_REASON_WORKTREE_REMOVAL.as_str(),
            )
        }
        (ContextTarget::Remote(branch, _), C::DeleteRemote) => {
            needs(remote_delete_request(branch).is_some(), copy::MENU_REASON_REMOTE_DELETE.as_str())
        }
        (
            ContextTarget::Folder { deletion: Some(deletion), .. },
            C::DeleteFolderBranches | C::DeleteFolderRemoteBranches,
        ) => needs(
            !deletion.branches.is_empty(),
            copy::MENU_REASON_FOLDER_NOTHING_DELETABLE.as_str(),
        )
        .or(deletion.unmerged.check(|_| None)),
        (ContextTarget::Branch(branch, _), C::Push | C::Pull) => {
            needs(branch.is_head, copy::MENU_REASON_NOT_CURRENT_BRANCH.as_str())
        }
        (ContextTarget::Branch(_, context), C::StartPullRequest) => {
            needs(context.has_remote, copy::MENU_REASON_NO_REMOTE.as_str())
        }
        (_, C::PinToLeft | C::HideRef | C::ShowRef | C::SoloRef | C::UnsoloRef) => {
            needs(ref_view(target).is_some(), copy::MENU_REASON_NO_REF.as_str())
        }
        (ContextTarget::Commit { remote_branch, has_remote, .. }, C::StartPullRequest) => {
            needs(*has_remote, copy::MENU_REASON_NO_REMOTE.as_str())
                .or(needs(remote_branch.is_some(), copy::MENU_REASON_NO_REMOTE_BRANCH.as_str()))
        }
        _ if command.is_review() => {
            let (_, context) = target.ref_context()?;
            needs(
                context.review != ReviewLookup::Unavailable,
                copy::MENU_REASON_PULL_REQUESTS_UNAVAILABLE.as_str(),
            )
        }
        (
            _,
            C::EditMessage
            | C::CherryPick
            | C::Revert
            | C::DropCommit
            | C::MoveUp
            | C::MoveDown
            | C::RebaseFromHere,
        ) => {
            let tip = tip(target)?;
            let parents = tip.parent_labels.len();
            let inspection = tip.inspection;
            match command {
                C::EditMessage => rewritable(head, inspection).or(inspection.check(|state| {
                    needs(state.has_parent, copy::MENU_REASON_ROOT_COMMIT.as_str())
                })),
                C::CherryPick => needs(
                    picks_of(target).is_some() || parents <= SINGLE_PARENT_COUNT,
                    copy::MENU_REASON_MERGE_COMMIT.as_str(),
                ),
                C::Revert => {
                    needs(parents > ROOT_PARENT_COUNT, copy::MENU_REASON_ROOT_COMMIT.as_str())
                }
                C::DropCommit => linear(parents, head, inspection),
                C::MoveUp => linear(parents, head, inspection).or(needs(
                    head.is_some_and(|head| head.target_sha != tip.sha),
                    copy::MENU_REASON_NO_NEWER_NEIGHBOR.as_str(),
                )),
                C::MoveDown => linear(parents, head, inspection).or(inspection.check(|state| {
                    needs(state.has_older_neighbor, copy::MENU_REASON_NO_OLDER_NEIGHBOR.as_str())
                })),
                C::RebaseFromHere => headed(head).or(inspection.check(|state| {
                    needs(!state.replay_blocked, copy::MENU_REASON_MERGE_IN_RANGE.as_str())
                })),
                _ => None,
            }
        }
        (ContextTarget::Sections(layout), C::ToggleSection(kind)) => {
            needs(layout.can_toggle(kind), copy::MENU_REASON_LAST_SECTION.as_str())
        }
        (ContextTarget::Header { tags, .. }, C::OpenRelease) => match tags {
            Some(count) => needs(*count >= RELEASE_MINIMUM_TAGS, copy::RELEASE_NO_TAGS.as_str()),
            None => Some(copy::RELEASE_TAGS_UNAVAILABLE.as_str()),
        },
        (
            ContextTarget::Worktree { current, locked, branch, .. },
            C::RemoveWorktree | C::RemoveWorktreeWithBranch,
        ) => needs(!*current && !*locked, copy::MENU_REASON_WORKTREE_REMOVAL.as_str()).or(needs(
            branch.is_some() || command == C::RemoveWorktree,
            copy::MENU_REASON_WORKTREE_NO_BRANCH.as_str(),
        )),
        _ => None,
    }
}

fn blocked_in_jujutsu(
    target: &ContextTarget,
    command: ContextCommand,
    head: Option<&BranchRef>,
) -> Option<&'static str> {
    match command {
        C::Checkout | C::Delete | C::EditMessage | C::DropCommit => None,
        C::MoveUp | C::MoveDown => tip(target).and_then(|tip| {
            let linear = tip.parent_labels.len() == SINGLE_PARENT_COUNT;
            needs(linear, copy::MENU_REASON_NOT_LINEAR.as_str())
        }),
        _ => blocked(target, command, head),
    }
}

fn picks_of(target: &ContextTarget) -> Option<&Picks> {
    match target {
        ContextTarget::Commit { picks, .. } => picks.as_ref(),
        _ => None,
    }
}

fn acted_count(target: &ContextTarget, command: ContextCommand) -> Option<usize> {
    if command == C::CherryPick {
        return picks_of(target).map(|picks| picks.commits.len());
    }
    let ContextTarget::WorkingFile { chosen, stash, .. } = target else {
        return None;
    };
    match command {
        C::CopyPath => Some(chosen.all.len()),
        C::StashFiles | C::StashUntrackedFiles => Some(stash.files),
        C::RestoreFile => Some(chosen.restorable.len()),
        C::StageFile | C::UnstageFile => Some(chosen.moving),
        C::IgnoreFile => Some(chosen.ignorable),
        _ => None,
    }
}

pub fn items(target: &ContextTarget, head: Option<&BranchRef>) -> Vec<ContextItem> {
    items_in(RepositoryKind::Git, target, head)
}

fn offered(kind: RepositoryKind, command: ContextCommand) -> bool {
    if matches!(command, C::EditCommit | C::MoveBranchHere) {
        return kind == RepositoryKind::Jujutsu;
    }
    !kind.is_lore()
        || matches!(command, C::SelectCommit | C::CopySha | C::CopyPath | C::OpenDiff)
        || matches!(command, C::StageFile | C::UnstageFile | C::RestoreFile)
        || command == C::OpenSettings
}

fn write_action(command: ContextCommand) -> Option<WriteAction> {
    match command {
        C::StageFile | C::UnstageFile | C::RestoreFile | C::ApplyPatch | C::PastePatch => {
            Some(WriteAction::Stage)
        }
        C::Checkout | C::CheckoutCommit | C::EditCommit => Some(WriteAction::Checkout),
        C::Rename
        | C::Delete
        | C::MoveBranchHere
        | C::SetUpstream
        | C::CreateBranch
        | C::StartWork
        | C::DeleteFolderBranches => Some(WriteAction::Branch),
        C::CreateTag | C::CreateAnnotatedTag | C::DeleteTag => Some(WriteAction::Tag),
        C::Merge
        | C::MergeFastForwardOnly
        | C::Revert
        | C::CherryPick
        | C::ResetCurrent
        | C::ResetSoft
        | C::ResetMixed
        | C::ResetHard
        | C::PurgeHistory
        | C::Bisect => Some(WriteAction::Rebase),
        C::Rebase
        | C::RebaseFromHere
        | C::EditMessage
        | C::DropCommit
        | C::MoveDown
        | C::MoveUp => Some(WriteAction::Rewrite),
        C::Pull => Some(WriteAction::Pull),
        C::ApplyStash | C::PopStash | C::DropStash | C::StashFiles | C::StashUntrackedFiles => {
            Some(WriteAction::Stash)
        }
        C::RemoveWorktree => Some(WriteAction::Workspace),
        C::CreateWorktree | C::RemoveWorktreeWithBranch | C::LockWorktree | C::UnlockWorktree => {
            Some(WriteAction::Worktree)
        }
        C::EditRemote | C::RemoveRemote => Some(WriteAction::Remote),
        C::GiveToAgent | C::RunAgentHere => Some(WriteAction::Agent),
        _ => None,
    }
}

pub fn items_in(
    kind: RepositoryKind,
    target: &ContextTarget,
    head: Option<&BranchRef>,
) -> Vec<ContextItem> {
    layout(target)
        .iter()
        .flat_map(|part| part.iter())
        .map(|commands| {
            commands
                .iter()
                .filter(|command| offered(kind, **command) && !hidden(target, **command))
                .map(|command| {
                    let reason = kind
                        .refusal_for(write_action(*command))
                        .map(|text| text.as_str())
                        .or_else(|| match kind {
                            RepositoryKind::Jujutsu => blocked_in_jujutsu(target, *command, head),
                            _ => blocked(target, *command, head),
                        });
                    ContextItem {
                        command: *command,
                        enabled: reason.is_none(),
                        reason,
                        separated: false,
                        count: folder_deletion(target, *command)
                            .map(|deletion| deletion.branches.len())
                            .or_else(|| acted_count(target, *command)),
                        checked: section_checked(target, *command),
                    }
                })
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty())
        .enumerate()
        .flat_map(|(group, listed)| {
            listed.into_iter().enumerate().map(move |(position, item)| ContextItem {
                separated: group > 0 && position == 0,
                ..item
            })
        })
        .collect()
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

fn published_pull_request(
    local: Option<&str>,
    remote_ref_name: String,
    expected_oid: String,
) -> Result<ContextEffect, OperationRefusal> {
    let (remote, branch) = remote_ref_name
        .strip_prefix(REMOTE_REFERENCE_ROOT)
        .and_then(|name| name.split_once('/'))
        .ok_or(OperationRefusal::ActionUnsupported)?;
    let head = match local {
        Some(local) => HeadChoice { branch: local.to_owned(), remote: None },
        None => HeadChoice { branch: branch.to_owned(), remote: Some(remote.to_owned()) },
    };
    Ok(ContextEffect::StartPullRequest { head, published: Some((remote_ref_name, expected_oid)) })
}

fn stash_effect(plan: ManagementPlan) -> ContextEffect {
    ContextEffect::Plan(OperationPlan {
        operations: vec![plan.operation],
        job: plan.job,
        failure: plan.failure,
    })
}

fn folder_deletion(target: &ContextTarget, command: ContextCommand) -> Option<&FolderDeletion> {
    match (target, command) {
        (
            ContextTarget::Folder { deletion: Some(deletion), .. },
            C::DeleteFolderBranches | C::DeleteFolderRemoteBranches,
        ) => Some(deletion),
        _ => None,
    }
}

fn branch_delete_request(branch: &BranchRef) -> BranchDeleteRequest {
    BranchDeleteRequest {
        branch_name: branch.name.clone(),
        force: false,
        expected_tip_oid: Some(branch.target_sha.clone()),
    }
}

impl ContextEffect {
    fn in_worktree(self, checkout: &Path) -> Self {
        match self {
            Self::Plan(plan) => Self::WorkingPlan { checkout: checkout.to_path_buf(), plan },
            other => other,
        }
    }
}

fn plan(
    command: ContextCommand,
    operation: MutationOperation,
) -> Result<ContextEffect, OperationRefusal> {
    let (job, failure) = command.job().ok_or(OperationRefusal::ActionUnsupported)?;
    Ok(ContextEffect::Plan(OperationPlan { operations: vec![operation], job, failure }))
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
    Ok(match (target, command) {
        (ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch, _), C::Checkout) => {
            ContextEffect::Switch(branch.name.clone())
        }
        (ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch, _), C::CopyName) => {
            ContextEffect::Copy(branch.name.clone(), copy::COPIED_BRANCH_NAME)
        }
        (ContextTarget::Tag(name, _), C::CopyName) => {
            ContextEffect::Copy(name.clone(), copy::COPIED_TAG_NAME)
        }
        (ContextTarget::Tag(name, Some(remote)), C::PushTag) => {
            ContextEffect::PushTag { tag: name.clone(), request: push_tag_request(name, remote) }
        }
        (ContextTarget::File { index, .. }, C::OpenDiff) => ContextEffect::OpenFile(*index),
        (ContextTarget::File { path, .. }, C::FileNotes) => {
            ContextEffect::FileNotes { checkout: None, path: path.clone() }
        }
        (ContextTarget::WorkingFile { checkout, path, .. }, C::FileNotes) => {
            ContextEffect::FileNotes { checkout: Some(checkout.clone()), path: path.clone() }
        }
        (ContextTarget::DiffLine(line), C::AddNote) => ContextEffect::AddNote(line.clone()),
        (ContextTarget::Issue(target), C::OpenIssue) => {
            ContextEffect::Issue(target.clone(), IssuesAction::OpenIssue)
        }
        (ContextTarget::Issue(target), C::StartWork) => {
            ContextEffect::Issue(target.clone(), IssuesAction::StartWork)
        }
        (ContextTarget::Issue(target), C::GiveToAgent) => {
            ContextEffect::Issue(target.clone(), IssuesAction::GiveToAgent)
        }
        (ContextTarget::Issue(target), C::CopyKey) => {
            ContextEffect::Copy(target.issue_id.clone(), copy::COPIED_ISSUE_KEY)
        }
        (ContextTarget::File { path, .. }, C::CopyPath) => {
            ContextEffect::Copy(path.clone(), copy::COPIED_PATH)
        }
        (ContextTarget::WorkingFile { chosen, .. }, C::CopyPath) => {
            let line = if chosen.all.len() > 1 { copy::COPIED_PATHS } else { copy::COPIED_PATH };
            ContextEffect::Copy(chosen.all.join(PATH_LINES), line)
        }
        (
            ContextTarget::File { path, .. } | ContextTarget::WorkingFile { path, .. },
            C::OpenDefault,
        ) => ContextEffect::OpenWorkingFile(path.clone()),
        (
            ContextTarget::File { path, .. } | ContextTarget::WorkingFile { path, .. },
            C::RevealFile,
        ) => ContextEffect::RevealWorkingFile(path.clone()),
        (
            ContextTarget::File { path, .. }
            | ContextTarget::ReviewFile(path)
            | ContextTarget::WorkingFile { path, .. },
            C::PurgeHistory,
        ) => ContextEffect::PurgeFromHistory(path.clone()),
        (ContextTarget::Branch(branch, _), C::Merge | C::MergeFastForwardOnly) => {
            head.ok_or(OperationRefusal::NoCurrentBranch)?;
            plan(
                command,
                MutationOperation::StartMerge {
                    revision: branch.name.clone(),
                    no_ff: false,
                    ff_only: command == C::MergeFastForwardOnly,
                    message: None,
                    cleanup: false,
                },
            )?
        }
        (ContextTarget::Branch(branch, _), C::Rebase) => {
            let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
            ContextEffect::Rebase {
                upstream: branch.target_sha.clone(),
                head: head.target_sha.clone(),
            }
        }
        (ContextTarget::Branch(branch, _), C::Delete) => plan(
            command,
            MutationOperation::DeleteBranch { request: branch_delete_request(branch) },
        )?,
        (ContextTarget::Folder { deletion: Some(deletion), .. }, C::DeleteFolderBranches) => {
            ContextEffect::DeleteLocalBranches(
                deletion.branches.iter().map(branch_delete_request).collect(),
            )
        }
        (ContextTarget::Folder { deletion: Some(deletion), .. }, C::DeleteFolderRemoteBranches) => {
            ContextEffect::DeleteRemoteBranches(
                deletion.branches.iter().filter_map(remote_delete_request).collect(),
            )
        }
        (ContextTarget::RemoteName { name, .. }, C::FetchRemote) => {
            ContextEffect::FetchRemote(name.clone())
        }
        (ContextTarget::RemoteName { url, .. }, C::CopyRemoteUrl) => {
            ContextEffect::Copy(url.clone(), copy::COPIED_REMOTE_URL)
        }
        (ContextTarget::RemoteName { .. }, C::EditRemote) => {
            ContextEffect::Management(ManagementAction::Open(ManagementTab::Remotes))
        }
        (ContextTarget::RemoteName { index, .. }, C::RemoveRemote) => {
            ContextEffect::RemoveRemote(*index)
        }
        (ContextTarget::Folder { prefix, .. }, C::CopyFolderPrefix) => {
            ContextEffect::Copy(prefix.clone(), copy::COPIED_FOLDER_PATH)
        }
        (ContextTarget::Folder { folders, .. }, C::ExpandAllFolders | C::CollapseAllFolders) => {
            ContextEffect::SetFolders {
                keys: folders.clone(),
                collapsed: command == C::CollapseAllFolders,
            }
        }
        (ContextTarget::Branch(branch, _), C::SelectCommit) => {
            ContextEffect::SelectCommit(branch.target_sha.clone())
        }
        (
            ContextTarget::Branch(_, BranchContext { worktree: Some(linked), .. }),
            C::OpenWorktreeTab,
        ) => ContextEffect::OpenWorktreeTab(linked.index),
        (
            ContextTarget::Branch(_, BranchContext { worktree: Some(linked), .. }),
            C::RemoveWorktreeWithBranch,
        ) => ContextEffect::RemoveWorktree { index: linked.index, with_branch: true },
        (ContextTarget::Remote(branch, _), C::DeleteRemote) => remote_delete_request(branch)
            .map(|request| ContextEffect::DeleteRemoteBranches(vec![request]))
            .ok_or(OperationRefusal::ActionUnsupported)?,
        (ContextTarget::Branch(_, _), C::Push) => ContextEffect::Run(CommandKind::Push),
        (ContextTarget::Branch(_, _), C::Pull) => ContextEffect::Run(CommandKind::Pull),
        (ContextTarget::RemoteTag { remote, tag, remote_object, .. }, C::DeleteRemote) => {
            ContextEffect::DeleteRemoteBranches(vec![DeleteRemoteBranchRequest {
                remote_name: remote.clone(),
                branch_name: format!("{TAG_REF_PREFIX}{tag}"),
                expected_remote_oid: Some(remote_object.clone()),
            }])
        }
        (ContextTarget::Tag(name, _), C::DeleteTag) => {
            plan(command, MutationOperation::DeleteTag { name: name.clone() })?
        }
        (ContextTarget::Stash(entry), C::ApplyStash) => stash_effect(apply_stash_plan(entry)),
        (ContextTarget::Stash(entry), C::PopStash) => stash_effect(pop_stash_plan(entry)),
        (ContextTarget::Stash(entry), C::DropStash) => stash_effect(drop_stash_plan(entry)),
        (ContextTarget::WorkingFile { path, group, .. }, C::OpenDiff) => {
            ContextEffect::SelectWorkingFile { path: path.clone(), group: *group }
        }
        (ContextTarget::WorkingFile { path, group, .. }, C::StageFile | C::UnstageFile) => {
            ContextEffect::ToggleWorkingFile { path: path.clone(), group: *group }
        }
        (ContextTarget::WorkingFile { chosen, checkout, .. }, C::RestoreFile) => plan(
            command,
            MutationOperation::RestorePaths {
                paths: chosen.restorable.clone(),
                confirm_without_backup: false,
                confirmed_unsaved_paths: Vec::new(),
            },
        )?
        .in_worktree(checkout),
        (
            ContextTarget::WorkingFile { stash, checkout, .. },
            C::StashFiles | C::StashUntrackedFiles,
        ) => plan(
            command,
            MutationOperation::SaveStash {
                request: StashSaveRequest {
                    message: None,
                    include_untracked: stash.untracked,
                    keep_index: false,
                    paths: stash.paths.clone(),
                },
            },
        )?
        .in_worktree(checkout),
        (ContextTarget::WorkingFile { path, group, .. }, C::IgnoreFile) => {
            ContextEffect::IgnoreWorkingFile { path: path.clone(), group: *group }
        }
        (ContextTarget::Worktree { path, .. }, C::InspectWorktree) => {
            ContextEffect::InspectWorktree(path.clone())
        }
        (ContextTarget::Worktree { path, branch, .. }, C::RunAgentHere) => {
            ContextEffect::RunAgentOnWorktree(TaskBase::new(path, branch.clone()))
        }
        (ContextTarget::Worktree { path, .. }, C::OpenWorktreeTerminal) => {
            ContextEffect::OpenWorktreeTerminal(path.clone())
        }
        (ContextTarget::Worktree { index, .. }, C::OpenWorktreeTab) => {
            ContextEffect::OpenWorktreeTab(*index)
        }
        (ContextTarget::Worktree { index, .. }, C::RemoveWorktree) => {
            ContextEffect::RemoveWorktree { index: *index, with_branch: false }
        }
        (ContextTarget::Worktree { index, .. }, C::RemoveWorktreeWithBranch) => {
            ContextEffect::RemoveWorktree { index: *index, with_branch: true }
        }
        (ContextTarget::Worktree { path, .. }, C::LockWorktree | C::UnlockWorktree) => plan(
            command,
            MutationOperation::WorktreeLock {
                request: WorktreeLockRequest {
                    worktree_path: path.clone(),
                    locked: command == C::LockWorktree,
                    reason: None,
                },
            },
        )?,
        (ContextTarget::Header { .. }, C::OpenSettings) => {
            ContextEffect::Surface(RepositorySurface::Settings)
        }
        (ContextTarget::Header { .. }, C::OpenRelease) => {
            ContextEffect::Surface(RepositorySurface::Releases)
        }
        (ContextTarget::Commit { sha, .. }, C::CheckoutCommit) => {
            ContextEffect::Switch(sha.clone())
        }
        (ContextTarget::Commit { sha, .. }, C::EditCommit) => {
            plan(command, MutationOperation::EditCommit { revision: sha.clone() })?
        }
        (ContextTarget::Commit { sha, .. }, C::MoveBranchHere) => {
            let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
            plan(
                command,
                MutationOperation::FastForwardBranch {
                    request: BranchFastForwardRequest {
                        branch_name: head.name.clone(),
                        target: Some(sha.clone()),
                        expected_tip_oid: Some(head.target_sha.clone()),
                    },
                },
            )?
        }
        (_, C::CreateBranch) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            ContextEffect::CreateBranchAt(oid.to_owned())
        }
        (_, C::CopySha) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            ContextEffect::Copy(oid.to_owned(), copy::COPIED_COMMIT_ID)
        }
        (ContextTarget::Commit { sha, .. }, C::SelectCommit) => {
            ContextEffect::SelectCommit(sha.clone())
        }
        (ContextTarget::Commit { sha, .. }, C::Bisect) => ContextEffect::Bisect(sha.clone()),
        (ContextTarget::Commit { sha, .. }, C::CiRuns) => ContextEffect::CiRuns(sha.clone()),
        (ContextTarget::Commit { sha, .. }, C::Explain) => ContextEffect::Explain(sha.clone()),
        (_, C::CompareWorkdir) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            ContextEffect::CompareWithWorkdir(oid.to_owned())
        }
        (_, C::ApplyPatch) => ContextEffect::ApplyPatch,
        (ContextTarget::Commit { sha, remote_branch, .. }, C::StartPullRequest) => {
            let remote_ref_name =
                remote_branch.clone().ok_or(OperationRefusal::ActionUnsupported)?;
            published_pull_request(None, remote_ref_name, sha.clone())?
        }
        (
            ContextTarget::Branch(branch, BranchContext { upstream: None, .. }),
            C::StartPullRequest,
        ) => {
            let head = HeadChoice { branch: branch.name.clone(), remote: None };
            ContextEffect::StartPullRequest { head, published: None }
        }
        (
            ContextTarget::Branch(branch, BranchContext { upstream: Some(remote), .. }),
            C::StartPullRequest,
        ) => published_pull_request(
            Some(&branch.name),
            remote.full_name.clone(),
            remote.target_sha.clone(),
        )?,
        (ContextTarget::Remote(remote, _), C::StartPullRequest) => {
            published_pull_request(None, remote.full_name.clone(), remote.target_sha.clone())?
        }
        (_, C::PinToLeft) => {
            let (id, _) = ref_view(target).ok_or(OperationRefusal::ActionUnsupported)?;
            ContextEffect::Pin(Some(id.to_owned()))
        }
        (_, C::UnpinFromLeft) => ContextEffect::Pin(None),
        (ContextTarget::Sections(_), C::ToggleSection(kind)) => ContextEffect::ToggleSection(kind),
        (_, C::HideRef | C::ShowRef) => {
            let (id, _) = ref_view(target).ok_or(OperationRefusal::ActionUnsupported)?;
            ContextEffect::ToggleHiddenRef(id.to_owned())
        }
        (_, C::SoloRef | C::UnsoloRef) => {
            let (id, _) = ref_view(target).ok_or(OperationRefusal::ActionUnsupported)?;
            ContextEffect::ToggleSoloRef(id.to_owned())
        }
        (ContextTarget::Commit { sha, .. }, C::CreatePatch) => {
            ContextEffect::CreatePatch(sha.clone())
        }
        (ContextTarget::Commit { sha, .. }, C::RebaseFromHere) => {
            let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
            ContextEffect::Rebase { upstream: sha.clone(), head: head.target_sha.clone() }
        }
        (ContextTarget::Commit { sha, parent_labels, picks, .. }, C::CherryPick) => {
            let (revisions, merge, expected) = match picks {
                Some(picks) => (picks.revisions(), picks.has_merge(), Some(picks.head.clone())),
                None => (vec![sha.clone()], parent_labels.len() > SINGLE_PARENT_COUNT, None),
            };
            if merge {
                return Err(OperationRefusal::ActionUnsupported);
            }
            ContextEffect::Plan(cherry_pick_plan(revisions, expected))
        }
        (_, C::DropCommit) => {
            let tip = tip(target).ok_or(OperationRefusal::ActionUnsupported)?;
            plan(
                command,
                MutationOperation::HistoryEdit {
                    edit: HistoryEdit::Drop { commit_oid: tip.sha.to_owned() },
                },
            )?
        }
        (_, C::MoveUp | C::MoveDown) => {
            let tip = tip(target).ok_or(OperationRefusal::ActionUnsupported)?;
            let direction = if command == C::MoveUp {
                CommitMoveDirection::Newer
            } else {
                CommitMoveDirection::Older
            };
            plan(
                command,
                MutationOperation::HistoryEdit {
                    edit: HistoryEdit::Move { commit_oid: tip.sha.to_owned(), direction },
                },
            )?
        }
        (_, C::Revert) => {
            let tip = tip(target).ok_or(OperationRefusal::ActionUnsupported)?;
            if tip.parent_labels.is_empty() {
                return Err(OperationRefusal::RootCommit);
            }
            plan(
                command,
                MutationOperation::RevertCommit {
                    request: RevertRequest {
                        commit_oid: tip.sha.to_owned(),
                        mainline_parent_index: (tip.parent_labels.len() > MERGE_PARENT_COUNT)
                            .then_some(mainline),
                    },
                    expected_head: None,
                },
            )?
        }
        _ if command.is_review() => {
            let (_, context) = target.ref_context().ok_or(OperationRefusal::ActionUnsupported)?;
            let ReviewLookup::Open(review) = &context.review else {
                return Err(OperationRefusal::ActionUnsupported);
            };
            match command {
                C::OpenPullRequestInBrowser => {
                    ContextEffect::OpenReviewInBrowser(ReviewTarget::clone(review))
                }
                _ => ContextEffect::OpenReview(ReviewTarget::clone(review)),
            }
        }
        (_, C::ResetSoft | C::ResetMixed | C::ResetHard) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            let mode = command.reset_mode().ok_or(OperationRefusal::ActionUnsupported)?;
            let head = head.ok_or(OperationRefusal::NoCurrentBranch)?;
            plan(
                command,
                MutationOperation::ResetBranch {
                    request: ResetRequest {
                        branch_name: head.name.clone(),
                        target_oid: oid.to_owned(),
                        target_expression: None,
                        mode,
                        expected_oid: None,
                        confirm_without_backup: false,
                        confirmed_unsaved_paths: Vec::new(),
                    },
                },
            )?
        }
        _ => return Err(OperationRefusal::ActionUnsupported),
    })
}

fn tip_oid(target: &ContextTarget) -> Option<&str> {
    match target {
        ContextTarget::Commit { sha, .. } => Some(sha),
        _ => target.ref_context().map(|(branch, _)| branch.target_sha.as_str()),
    }
}

fn ref_view(target: &ContextTarget) -> Option<(&str, RefView)> {
    match target {
        ContextTarget::Branch(branch, context) => Some((branch.full_name.as_str(), context.view)),
        ContextTarget::Remote(branch, context) => Some((branch.full_name.as_str(), context.view)),
        ContextTarget::Commit { primary: Some(primary), .. } => {
            Some((primary.id.as_str(), primary.view))
        }
        _ => None,
    }
}

fn viewed(target: &ContextTarget, pick: impl Fn(&RefView) -> bool) -> bool {
    ref_view(target).is_some_and(|(_, view)| pick(&view))
}

fn full_message(summary: &str, body: Option<&str>) -> String {
    match body.map(str::trim).filter(|body| !body.is_empty()) {
        Some(body) => format!("{summary}\n\n{body}"),
        None => summary.to_owned(),
    }
}

pub fn submit(
    target: &ContextTarget,
    command: ContextCommand,
    answers: &[String],
    sign: bool,
) -> Result<ContextEffect, OperationRefusal> {
    let given = answers.first().filter(|answer| !answer.trim().is_empty());
    let given = given.ok_or(OperationRefusal::EmptyName)?;
    if command == C::PastePatch {
        return Ok(ContextEffect::Plan(apply_patch_plan(format!("{given}\n"))));
    }
    let name = given.trim();
    let second = answers.get(1).map(|answer| answer.trim()).filter(|answer| !answer.is_empty());
    let operation = match (target, command) {
        (ContextTarget::Worktree { path, .. }, C::CompareWorktree) => {
            return Ok(ContextEffect::CompareWorktree {
                path: path.clone(),
                target: name.to_owned(),
            });
        }
        (ContextTarget::Branch(branch, _), C::Rename) => MutationOperation::RenameBranch {
            request: BranchRenameRequest {
                current_name: branch.name.clone(),
                new_name: name.to_owned(),
            },
        },
        (ContextTarget::Branch(branch, _), C::SetUpstream) => {
            MutationOperation::SetBranchUpstream {
                request: BranchUpstreamRequest {
                    branch_name: format!("{}{}", copy::GIT_LOCAL_BRANCH_PREFIX, branch.name),
                    upstream_ref: name.to_owned(),
                    automatic: false,
                },
            }
        }
        (_, C::CreateTag | C::CreateAnnotatedTag) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            let annotation = if command == C::CreateAnnotatedTag {
                let message = second.ok_or(OperationRefusal::EmptyName)?;
                Some(TagAnnotation { message: message.to_owned() })
            } else {
                None
            };
            MutationOperation::CreateTag {
                request: TagCreateRequest {
                    tag_name: name.to_owned(),
                    target_oid: oid.to_owned(),
                    annotation,
                    sign,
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
        (_, C::EditMessage) => {
            let oid = tip_oid(target).ok_or(OperationRefusal::ActionUnsupported)?;
            MutationOperation::HistoryEdit {
                edit: HistoryEdit::Reword { commit_oid: oid.to_owned(), message: name.to_owned() },
            }
        }
        _ => return Err(OperationRefusal::ActionUnsupported),
    };
    plan(command, operation)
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
    preview: Option<Preview>,
    choosing_mainline: bool,
    choosing_reset: bool,
    prompt: Option<Prompt>,
    sign: Option<TagSigning>,
    highlight: MenuHighlight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagSigning {
    Offered(bool),
    Configured,
}

#[derive(Debug, Clone, Copy)]
struct Confirmation {
    command: ContextCommand,
    mainline: u32,
}

#[derive(Debug, Clone)]
struct Preview {
    head: Option<HeadTip>,
    read: ConsequenceRead,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HeadTip {
    name: String,
    oid: String,
}

fn head_tip(head: Option<&BranchRef>) -> Option<HeadTip> {
    head.map(|branch| HeadTip { name: branch.name.clone(), oid: branch.target_sha.clone() })
}

#[derive(Debug, Default)]
pub struct ContextMenu {
    open: Option<Open>,
    held: Vec<HeldPrompt>,
    generation: u64,
}

#[derive(Debug)]
struct HeldPrompt {
    command: ContextCommand,
    commit: Option<String>,
    text: String,
}

impl Open {
    fn commit(&self) -> Option<&str> {
        tip(&self.target).map(|tip| tip.sha)
    }

    fn typed_prompt(&self) -> Option<(ContextCommand, &str)> {
        let prompt = self.prompt.as_ref()?;
        let multiline =
            matches!(prompt.command, ContextCommand::EditMessage | ContextCommand::PastePatch);
        let text = prompt.text.as_deref()?;
        let changed = !text.trim().is_empty()
            && initial_text(&self.target, prompt.command, 0).as_deref() != Some(text);
        (multiline && changed).then_some((prompt.command, text))
    }
}

fn initial_text(target: &ContextTarget, command: ContextCommand, stage: usize) -> Option<String> {
    match (target, command, stage) {
        (ContextTarget::Branch(branch, _), ContextCommand::Rename, 0) => Some(branch.name.clone()),
        (ContextTarget::Branch(branch, _), ContextCommand::SetUpstream, 0) => {
            branch.upstream.clone()
        }
        (_, ContextCommand::EditMessage, 0) => {
            tip(target).map(|tip| full_message(tip.summary, tip.body))
        }
        _ => None,
    }
}

fn is_merge(target: &ContextTarget) -> bool {
    tip(target).is_some_and(|tip| tip.parent_labels.len() > MERGE_PARENT_COUNT)
}

const PATH_LINES: &str = "\n";

fn discard_subject(chosen: &WorkingChoice) -> String {
    let discarded = match chosen.restorable.as_slice() {
        [path] => path.clone(),
        paths => copy::selected_files(paths.len()),
    };
    let kept = |group| chosen.kept.iter().filter(|kept| **kept == group).count();
    let stays = copy::not_discarded(
        kept(WorkingGroup::Untracked),
        kept(WorkingGroup::Staged),
        kept(WorkingGroup::Conflicted),
    );
    match stays {
        Some(stays) => [discarded, stays].join(PATH_LINES),
        None => discarded,
    }
}

fn subject(target: &ContextTarget) -> Option<String> {
    Some(match target {
        ContextTarget::Branch(branch, _) | ContextTarget::Remote(branch, _) => branch.name.clone(),
        ContextTarget::Tag(name, _) | ContextTarget::RemoteName { name, .. } => name.clone(),
        ContextTarget::RemoteTag { remote, tag, remote_object, local_object } => {
            copy::tag_at_remote_subject(
                remote,
                tag,
                &short_oid(remote_object),
                (remote_object != local_object).then(|| short_oid(local_object)).as_deref(),
            )
        }
        ContextTarget::Stash(entry) => entry.message.clone(),
        ContextTarget::Commit { sha, summary, .. } => {
            copy::confirm_commit_subject(&short_oid(sha), summary)
        }
        ContextTarget::WorkingFile { path, .. }
        | ContextTarget::File { path, .. }
        | ContextTarget::ReviewFile(path)
        | ContextTarget::Worktree { path, .. } => path.clone(),
        ContextTarget::DiffLine(line) => line.path.clone(),
        ContextTarget::Issue(target) => target.issue_id.clone(),
        ContextTarget::Saved(_, row) => row.name.clone(),
        ContextTarget::Header { .. } | ContextTarget::Sections(_) => return None,
        ContextTarget::Folder { prefix, deletion, .. } => {
            let deletion = deletion.as_ref()?;
            let Inspection::Ready(unmerged) = &deletion.unmerged else {
                return None;
            };
            copy::folder_subject(
                prefix,
                deletion.branches.len(),
                deletion.remote.as_deref(),
                deletion.skipped,
                *unmerged,
            )
        }
    })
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
        if let Some(inspection) = self.live_target(generation).and_then(tip_inspection_mut) {
            *inspection = resolved;
        }
    }

    pub fn review_query(&self) -> Option<(String, String)> {
        let (branch, _) = self.target()?.ref_context()?;
        Some((review_head(branch)?.to_owned(), branch.target_sha.clone()))
    }

    pub fn resolve_review(&mut self, lookup: ReviewLookup) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if let Some(context) = open.target.ref_context_mut() {
            context.review = lookup;
        }
    }

    pub fn resolve_unmerged(&mut self, generation: u64, resolved: Inspection<Vec<String>>) {
        let Some(ContextTarget::Folder { deletion: Some(deletion), .. }) =
            self.live_target(generation)
        else {
            return;
        };
        deletion.unmerged = match resolved {
            Inspection::Inspecting => Inspection::Inspecting,
            Inspection::Failed => Inspection::Failed,
            Inspection::Ready(names) => {
                deletion.branches.retain(|branch| !names.contains(&branch.name));
                Inspection::Ready(names.len())
            }
        };
    }

    pub fn resolve_rebase(&mut self, generation: u64, resolved: Inspection<RebaseAvailability>) {
        if let Some(ContextTarget::Branch(_, context)) = self.live_target(generation) {
            context.rebase = resolved;
        }
    }

    fn keep_typed(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        if let Some((command, text)) = open.typed_prompt() {
            let commit = open.commit().map(str::to_owned);
            let held = HeldPrompt { command, commit, text: text.to_owned() };
            self.held.retain(|old| (old.command, &old.commit) != (command, &held.commit));
            self.held.push(held);
        }
    }

    pub fn dismiss(&mut self) {
        self.keep_typed();
        self.close();
    }

    pub fn typed_commands(&self) -> impl Iterator<Item = ContextCommand> {
        let open = self.open.as_ref().and_then(Open::typed_prompt).map(|(command, _)| command);
        self.held.iter().map(|held| held.command).chain(open)
    }

    pub fn discard_typed(&mut self) {
        self.held.clear();
        if self.open.as_ref().and_then(Open::typed_prompt).is_some() {
            self.close();
        }
    }

    pub fn open(&mut self, target: ContextTarget) {
        self.keep_typed();
        self.generation += 1;
        self.open = Some(Open {
            target,
            confirm: None,
            preview: None,
            choosing_mainline: false,
            choosing_reset: false,
            prompt: None,
            sign: None,
            highlight: MenuHighlight::default(),
        });
    }

    pub fn offer_signing(&mut self, generation: u64, rows: &[SigningRow]) {
        let current = self.generation;
        let value = |key: SigningKey| {
            let row = rows.iter().find(|row| row.key == key)?;
            row.effective.as_ref()?.value.as_deref()
        };
        let signing = match value(SigningKey::TagSign) {
            Some(CONFIG_TRUE) => Some(TagSigning::Configured),
            _ => value(SigningKey::Key).map(|_| TagSigning::Offered(false)),
        };
        if let Some(open) = self.open.as_mut().filter(|_| generation == current) {
            open.sign = signing;
        }
    }

    pub fn signing(&self) -> Option<(ContextCommand, TagSigning)> {
        let open = self.open.as_ref()?;
        let command = open.prompt.as_ref()?.command;
        let tagging = matches!(command, C::CreateTag | C::CreateAnnotatedTag);
        Some((command, open.sign.filter(|_| tagging)?))
    }

    pub fn toggle_sign(&mut self) {
        let sign = self.open.as_mut().and_then(|open| open.sign.as_mut());
        if let Some(TagSigning::Offered(sign)) = sign {
            *sign = !*sign;
        }
    }

    pub fn set_push_remote(&mut self, remote: Option<&str>) {
        let target = self.open.as_mut().map(|open| &mut open.target);
        if let Some(ContextTarget::Tag(_, held)) = target {
            *held = remote.map(str::to_owned);
        }
    }

    pub fn item_label(&self, item: &ContextItem) -> String {
        match (item.command, self.target()) {
            (C::PushTag, Some(ContextTarget::Tag(_, Some(remote)))) => copy::menu_push_tag(remote),
            _ => item.label(),
        }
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
        let tip_subject = tip(&open.target)
            .map(|tip| copy::confirm_commit_subject(&short_oid(tip.sha), tip.summary));
        let subject = match (confirm.command, is_merge(&open.target), tip_subject) {
            (ContextCommand::RestoreFile, _, _) => match &open.target {
                ContextTarget::WorkingFile { chosen, .. } => discard_subject(chosen),
                _ => subject(&open.target)?,
            },
            (ContextCommand::CherryPick, _, _) => picks_of(&open.target)?.question(),
            (ContextCommand::PushTag, _, _) => match &open.target {
                ContextTarget::Tag(name, Some(remote)) => copy::push_tag_subject(name, remote),
                _ => return None,
            },
            (ContextCommand::Revert, true, Some(commit)) => {
                copy::confirm_mainline_subject(&commit, confirm.mainline)
            }
            (ContextCommand::Revert | ContextCommand::DropCommit, _, Some(commit)) => commit,
            _ => subject(&open.target)?,
        };
        let remote_tag = matches!(open.target, ContextTarget::RemoteTag { .. });
        Some(ManagementConfirmation {
            title: match confirm.command {
                _ if remote_tag => copy::TAG_DELETE_AT_REMOTE_TITLE.as_str(),
                C::RestoreFile => copy::DISCARD_CHANGES_TITLE.as_str(),
                command => command.label(),
            },
            warning: match acted_count(&open.target, confirm.command) {
                Some(count) if confirm.command == C::RestoreFile && count > 1 => {
                    copy::DISCARD_FILES_WARNING.as_str()
                }
                _ if remote_tag => copy::TAG_DELETE_AT_REMOTE_WARNING.as_str(),
                _ => confirm.command.warning()?,
            },
            confirm: copy::COMMON_CONFIRM.as_str(),
            subject,
        })
    }

    pub fn confirmation_may_prefer_revert(&self) -> bool {
        self.open
            .as_ref()
            .and_then(|open| open.confirm)
            .is_some_and(|confirm| confirm.command == C::DropCommit)
    }

    pub fn preview_request(
        &mut self,
        head: Option<&BranchRef>,
    ) -> Option<(u64, DestructiveOperation, bool)> {
        let open = self.open.as_mut()?;
        let command = open
            .confirm
            .map(|confirm| confirm.command)
            .or_else(|| open.prompt.as_ref().map(|prompt| prompt.command))?;
        let operation = match command {
            C::EditMessage => DestructiveOperation::HistoryEdit {
                edit: HistoryEdit::Reword {
                    commit_oid: tip(&open.target)?.sha.to_owned(),
                    message: String::new(),
                },
            },
            C::ResetHard => DestructiveOperation::ResetHard {
                branch_name: head?.name.clone(),
                target_oid: tip_oid(&open.target)?.to_owned(),
            },
            C::DropCommit => {
                DestructiveOperation::DropCommit { commit_oid: tip(&open.target)?.sha.to_owned() }
            }
            C::Revert => DestructiveOperation::RevertCommit {
                commit_oid: tip(&open.target)?.sha.to_owned(),
                mainline_parent_index: open.confirm?.mainline,
            },
            C::Delete => DestructiveOperation::DeleteBranches {
                remote: None,
                branch_names: match &open.target {
                    ContextTarget::Branch(branch, _) => vec![branch.name.clone()],
                    _ => return None,
                },
            },
            C::DeleteFolderBranches => DestructiveOperation::DeleteBranches {
                remote: None,
                branch_names: match &open.target {
                    ContextTarget::Folder { deletion: Some(deletion), .. } => {
                        deletion.branches.iter().map(|branch| branch.name.clone()).collect()
                    }
                    _ => return None,
                },
            },
            C::DeleteTag => match &open.target {
                ContextTarget::Tag(name, _) => {
                    DestructiveOperation::DeleteTag { name: name.clone() }
                }
                _ => return None,
            },
            C::DropStash => match &open.target {
                ContextTarget::Stash(entry) => {
                    DestructiveOperation::DropStash { oid: entry.oid.clone() }
                }
                _ => return None,
            },
            C::RestoreFile => match &open.target {
                ContextTarget::WorkingFile { chosen, .. } => {
                    DestructiveOperation::DiscardFiles { paths: chosen.restorable.clone() }
                }
                _ => return None,
            },
            _ => return None,
        };
        let checks_remote = matches!(command, C::EditMessage | C::DropCommit);
        let read = match operation {
            DestructiveOperation::DeleteBranches { .. }
            | DestructiveOperation::DeleteTag { .. }
            | DestructiveOperation::DropStash { .. }
            | DestructiveOperation::DiscardFiles { .. } => ConsequenceRead::Checking,
            _ => ConsequenceRead::Pending { checks_remote },
        };
        open.preview = Some(Preview { head: head_tip(head), read });
        Some((self.generation, operation, checks_remote))
    }

    pub fn set_consequence(&mut self, generation: u64, read: ConsequenceRead) {
        let current = self.generation;
        let open = self.open.as_mut().filter(|_| generation == current);
        if let Some(preview) = open.and_then(|open| open.preview.as_mut()) {
            preview.read = match preview.read {
                ConsequenceRead::Checking => read.or_unchecked(),
                _ => read,
            };
        }
    }

    pub fn consequence_view(&self) -> ConsequenceView {
        let refused = self.open.as_ref().is_some_and(|open| {
            open.confirm.is_some_and(|confirm| confirm.command == C::CherryPick)
                && picks_of(&open.target).is_some_and(Picks::has_merge)
        });
        if refused {
            return ConsequenceView::unconfirmed();
        }
        let preview = self.open.as_ref().and_then(|open| open.preview.as_ref());
        let view = match preview.map(|preview| &preview.read) {
            Some(read) => ConsequenceView::of(read),
            None => ConsequenceView::none(),
        };
        match self.open.as_ref().map(|open| (open.confirm, &open.target)) {
            Some((Some(confirm), ContextTarget::WorkingFile { chosen, .. }))
                if confirm.command == C::RestoreFile && chosen.restorable.len() > 1 =>
            {
                view.listing(&chosen.restorable)
            }
            _ => view,
        }
    }

    pub fn picker(&self) -> Option<Picker<'_>> {
        let open = self.open.as_ref()?;
        if open.choosing_mainline {
            return tip(&open.target).map(|tip| Picker::Mainline(tip.parent_labels));
        }
        open.choosing_reset.then_some(Picker::ResetMode(RESET_MODES))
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

    pub fn prompt_text(&self) -> &str {
        match self.prompt() {
            Some((_, Some(text))) => text,
            _ => "",
        }
    }

    pub fn prompt_label(&self) -> Option<&'static str> {
        let open = self.open.as_ref()?;
        let prompt = open.prompt.as_ref()?;
        prompt.command.prompt_stages().get(prompt.answers.len()).map(|text| text.as_str())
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
            let commit = open.commit();
            let held = self
                .held
                .iter()
                .position(|held| held.command == command && held.commit.as_deref() == commit);
            let text = match held {
                Some(index) => Some(self.held.remove(index).text),
                None => initial_text(&open.target, command, 0),
            };
            open.prompt = Some(Prompt { command, answers: Vec::new(), text });
            return Ok(None);
        }
        if command == ContextCommand::ResetCurrent {
            open.choosing_reset = true;
            open.highlight = MenuHighlight::default();
            return Ok(None);
        }
        if command == ContextCommand::Revert && is_merge(&open.target) {
            open.choosing_mainline = true;
            open.highlight = MenuHighlight::default();
            return Ok(None);
        }
        if command.destructive()
            || command == C::PushTag
            || (command == C::CherryPick && picks_of(&open.target).is_some())
            || (matches!(command, C::MoveUp | C::MoveDown) && !move_target_is_local(&open.target))
        {
            open.confirm = Some(Confirmation { command, mainline: FIRST_MAINLINE_PARENT });
            return Ok(None);
        }
        let outcome = effect(&open.target, command, head)?;
        self.close();
        Ok(Some(outcome))
    }

    pub fn take_saved(&mut self, command: ContextCommand) -> Option<SavedAction> {
        let ContextTarget::Saved(kind, row) = self.target()? else {
            return None;
        };
        let id = row.id.clone();
        let action = match command {
            C::SavedEdit => SavedAction::Edit(id),
            C::SavedMoveUp => SavedAction::MoveView(id, ViewMove::Up),
            C::SavedMoveDown => SavedAction::MoveView(id, ViewMove::Down),
            C::SavedDelete => SavedAction::AskDelete(*kind, id),
            _ => return None,
        };
        self.close();
        Some(action)
    }

    pub fn choose_mainline(&mut self, parent: u32) -> Result<(), OperationRefusal> {
        let Some(open) = self.open.as_mut() else {
            return Ok(());
        };
        let tip = tip(&open.target).ok_or(OperationRefusal::ActionUnsupported)?;
        let within = usize::try_from(parent)
            .is_ok_and(|index| (1..=tip.parent_labels.len()).contains(&index));
        if !within {
            return Err(OperationRefusal::InvalidMainline);
        }
        open.choosing_mainline = false;
        open.confirm = Some(Confirmation { command: ContextCommand::Revert, mainline: parent });
        Ok(())
    }

    pub fn preview_current(&self, head: Option<&BranchRef>) -> bool {
        let preview = self.open.as_ref().and_then(|open| open.preview.as_ref());
        preview.is_none_or(|preview| preview.head == head_tip(head))
    }

    pub fn confirm(
        &mut self,
        head: Option<&BranchRef>,
    ) -> Result<Option<ContextEffect>, OperationRefusal> {
        if !self.preview_current(head) || !self.consequence_view().confirmable {
            self.close();
            return Err(OperationRefusal::TargetChanged);
        }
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

    pub fn submit_prompt(&mut self) -> Result<Option<ContextEffect>, OperationRefusal> {
        let Some(open) = self.open.as_mut() else {
            return Ok(None);
        };
        let Some(prompt) = open.prompt.as_mut() else {
            return Ok(None);
        };
        let command = prompt.command;
        let blank = match command {
            ContextCommand::EditMessage => OperationRefusal::BlankRewordMessage,
            _ => OperationRefusal::EmptyName,
        };
        let text = prompt.text.as_deref().filter(|text| !text.trim().is_empty()).ok_or(blank)?;
        let answer = match command {
            ContextCommand::PastePatch => text.to_owned(),
            _ => text.trim().to_owned(),
        };
        let mut answers = prompt.answers.clone();
        answers.push(answer);
        if answers.len() < command.prompt_stages().len() {
            prompt.text = initial_text(&open.target, command, answers.len());
            prompt.answers = answers;
            return Ok(None);
        }
        let outcome =
            submit(&open.target, command, &answers, open.sign == Some(TagSigning::Offered(true)))?;
        self.close();
        Ok(Some(outcome))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Picker<'a> {
    Mainline(&'a [String]),
    ResetMode(&'static [ContextCommand]),
}

impl Picker<'_> {
    pub fn entry_count(&self) -> usize {
        match self {
            Self::Mainline(parents) => parents.len(),
            Self::ResetMode(modes) => modes.len(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextAction {
    Activate(ContextCommand),
    ChooseMainline(u32),
    Confirm,
    Submit,
    ToggleSign,
    Cancel,
    Dismiss,
    Move(HighlightStep),
}
