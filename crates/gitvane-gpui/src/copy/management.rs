use super::{ACTION_REMOVE, LIST_SEPARATOR};

pub const MANAGE_WORKTREES: &str = "Worktrees";
pub const MANAGE_STASHES: &str = "Stashes";
pub const MANAGE_SUBMODULES: &str = "Submodules";
pub const MANAGE_SUBTREES: &str = "Subtrees";
pub const MANAGE_BRANCH_HEALTH: &str = "Branch health";
pub const MANAGE_BRANCHES: &str = "Branch";
pub const MANAGE_REMOTES: &str = "Remotes";
pub const MANAGE_TEAM_DOCUMENTS: &str = "Team documents";
pub const TEAM_DOCUMENTS_HINT: &str = "Create a graph document for this repository, sync one through a remote, or move the documents \
     of a checkout that was moved or cloned again here";
pub const TEAM_DOCUMENT_CREATE: &str = "Create document";
pub const TEAM_DOCUMENT_TAKE_OWNERSHIP: &str =
    "Move from another repository (shares both repositories' reviews)";
pub const JOB_CREATING_TEAM_DOCUMENT: &str = "Creating team document";
pub const TEAM_DOCUMENT_CREATE_FAILED: &str = "Could not create the team document";
pub const TEAM_DOCUMENT_CREATED: &str = "Team document created";
pub const JOB_PLANNING_TEAM_DOCUMENT_REBIND: &str = "Looking for the old checkout";
pub const TEAM_DOCUMENT_REBIND: &str = "Move from old checkout";
pub const JOB_REBINDING_TEAM_DOCUMENT: &str = "Moving team documents";
pub const TEAM_DOCUMENT_REBIND_FAILED: &str = "Could not move the team documents";
const TEAM_DOCUMENTS_REBOUND: &str = "Team documents moved to this repository: ";
pub const TEAM_DOCUMENTS_ALREADY_BOUND: &str = "This repository already holds the team document";
const TEAM_DOCUMENTS_CONTESTED: &str =
    "Moved, but another repository also saved them; sync them with the move option enabled: ";
const TEAM_DOCUMENTS_LINE_SEPARATOR: &str = "\n";
pub const REBIND_TITLE: &str = "Is the old checkout gone?";
pub const REBIND_WARNING: &str = "Another checkout holds these team documents. If it still exists, it loses them and their \
     trusted devices.";
pub const REBIND_CONFIRM: &str = "It is gone, move them";
const REBIND_FROM_UNKNOWN: &str = "GitVane does not know where the old checkout was.";
const REBIND_FROM_UNREACHABLE: &str =
    "The old checkout can be one of these, which cannot be opened now: ";
pub const TEAM_DOCUMENT_SYNC: &str = "Sync document";
pub const TEAM_DOCUMENT_PLACEHOLDER: &str = "multiplan";
pub const JOB_SYNCING_TEAM_DOCUMENT: &str = "Syncing team document";
pub const TEAM_DOCUMENT_SYNC_FAILED: &str = "Could not sync the team document";
pub const TEAM_DOCUMENT_SKIPPED: &str = "The team document sync skipped refs it could not verify";
pub const REFUSAL_TEAM_DOCUMENT_SPEC: &str =
    "Enter a valid document identifier and a remote without spaces";
pub const MANAGE_CLOSE: &str = "Close";

pub const BRANCH_INLINE_PLACEHOLDER: &str = "enter branch name";
pub const BRANCH_TARGET_UNAVAILABLE: &str =
    "The commit to branch from is not in the loaded history";
pub const JOB_CREATING_BRANCH: &str = "Creating branch";
pub const BRANCH_CREATE_FAILED: &str = "Could not create the branch";

pub const REMOTE_ADD: &str = "Add remote";
pub const REMOTE_NAME_PLACEHOLDER: &str = "origin";
pub const REMOTE_URL_PLACEHOLDER: &str = "https://host/repo.git";
pub const REMOTE_EDIT: &str = "Edit";
pub const REMOTE_EDIT_TITLE: &str = "Edit remote";
pub const REMOTE_SAVE: &str = "Save remote";
pub const MANAGE_REPOSITORY: &str = "Manage repository";
pub const REMOTES_EMPTY: &str = "No configured remotes";
pub const JOB_ADDING_REMOTE: &str = "Adding remote";
pub const JOB_SAVING_REMOTE: &str = "Saving remote";
pub const JOB_REMOVING_REMOTE: &str = "Removing remote";
pub const REMOTE_ADD_FAILED: &str = "Could not add the remote";
pub const REMOTE_SAVE_FAILED: &str = "Could not save the remote";
pub const REMOTE_REMOVE_FAILED: &str = "Could not remove the remote";
pub const REFUSAL_REMOTE_SPEC: &str = "Enter the remote name and URL";
pub const REFUSAL_REMOTE_NAME: &str = "Enter one new remote name";
pub const REMOVE_REMOTE_TITLE: &str = "Remove this remote?";
pub const REMOVE_REMOTE_WARNING: &str =
    "The remote and its remote-tracking branches are deleted from this repository.";

pub use remove_subject as remove_remote_subject;

pub fn team_documents_rebound(documents: &[String], contested: &[String]) -> String {
    [(TEAM_DOCUMENTS_REBOUND, documents), (TEAM_DOCUMENTS_CONTESTED, contested)]
        .into_iter()
        .filter(|(_, documents)| !documents.is_empty())
        .map(|(label, documents)| format!("{label}{}", documents.join(LIST_SEPARATOR)))
        .collect::<Vec<_>>()
        .join(TEAM_DOCUMENTS_LINE_SEPARATOR)
}

pub const SUBTREE_ADDRESS_TITLE: &str = "Sign in at this address?";
pub const SUBTREE_ADDRESS_WARNING: &str = "This address comes from the repository itself, not from \
     you. Check the host before GitVane signs in there.";
pub const SUBTREE_ADDRESS_CONFIRM: &str = "Sign in there";

pub fn subtree_address_host(host: &str) -> String {
    format!("Host: {host}")
}

pub fn subtree_address_user(user: &str) -> String {
    format!("User: {user}")
}

pub fn subtree_address_line(url: &str) -> String {
    format!("Address: {url}")
}

pub fn rebind_subject(
    documents: usize,
    trusted_devices: usize,
    unreachable: &[String],
    repository: &str,
) -> String {
    let from = if unreachable.is_empty() {
        REBIND_FROM_UNKNOWN.to_owned()
    } else {
        format!("{REBIND_FROM_UNREACHABLE}{}", unreachable.join(LIST_SEPARATOR))
    };
    format!(
        "Move {} and {} to {repository}. {from}",
        super::plural(documents, "document", "documents"),
        super::plural(trusted_devices, "trusted device", "trusted devices")
    )
}

pub const WORKTREE_REMOVE_REGISTRATION: &str = "Remove registration";
pub const WORKTREE_DETACHED: &str = "Detached";
pub const WORKTREE_MISSING: &str = "Unavailable: the worktree path no longer exists";
pub const WORKTREE_DENIED: &str = "Unavailable: permission denied";
pub const WORKTREE_INVALID: &str = "Unavailable: not a Git repository";
pub const WORKTREE_REMOVE_CURRENT: &str = "The open worktree cannot be removed.";
pub const WORKTREE_REMOVE_LOCKED: &str = "Unlock this worktree before removing it.";
pub const WORKTREE_REMOVE_LEASED: &str = "Stop the agent before removing this worktree.";
pub const WORKTREE_LOCK: &str = "Lock";
pub const WORKTREE_UNLOCK: &str = "Unlock";
pub const WORKTREE_REMOVE_WITH_BRANCH: &str = "Remove with branch";
pub const WORKTREES_PRUNE: &str = "Prune worktrees";
pub const LEASE_BREAK: &str = "Stop agent";
pub const LEASE_UNCONFIRMED: &str = "Agent lease status could not be confirmed";
pub const WORKTREE_EMPTY: &str = "This repository has no worktrees";

pub const STASH_INCLUDE_UNTRACKED: &str = "Include untracked files";
pub const STASH_MESSAGE_PLACEHOLDER: &str = "Stash message";
pub const STASH_APPLY: &str = "Apply";
pub const STASH_POP: &str = "Pop";
pub const STASH_DROP: &str = "Drop";
pub const STASH_DROP_CONFIRM_YES: &str = "Yes, drop it";
pub const STASH_NO_MESSAGE: &str = "(no message)";
pub const STASH_NO_BRANCH: &str = "detached";
pub fn stash_tooltip(message: &str, branch: &str) -> String {
    format!("{message} · {branch}")
}

pub const STASH_EMPTY: &str = "There are no stashes";

pub const SUBMODULE_INSPECT: &str = "Inspect";
pub const RETRY: &str = "Retry";
pub const RETRY_UNAVAILABLE: &str = "The repository closed before the retry could run";
pub const SUBMODULE_INIT: &str = "Init";
pub const SUBMODULE_SYNC_URL: &str = "Sync URL";
pub const SUBMODULE_ADD: &str = "Add submodule";
pub const SUBMODULE_ADD_SUBMIT: &str = "Add";
pub const SUBMODULE_CHANGE_URL: &str = "Change address";
pub const SUBMODULE_CHANGE_SUBMIT: &str = "Change";
pub const SUBMODULE_FORM_ADDRESS: &str = "Address";
pub const SUBMODULE_FORM_FOLDER: &str = "Folder";
pub const SUBMODULE_FORM_BRANCH: &str = "Branch (optional)";
pub const SUBMODULE_BRANCH_PLACEHOLDER: &str = "main";
pub const JOB_ADDING_SUBMODULE: &str = "Adding submodule";
pub const SUBMODULE_ADD_FAILED: &str = "Could not add the submodule";
pub const JOB_CHANGING_SUBMODULE_URL: &str = "Changing submodule address";
pub const SUBMODULE_URL_FAILED: &str = "Could not change the submodule address";
pub const REFUSAL_SUBMODULE_ADDRESS: &str =
    "This relative address cannot be resolved against the remote";
pub const REFUSAL_SUBMODULE_SPEC: &str = "Enter an address and a folder";
pub const SUBMODULE_UPDATE: &str = "Update";
pub const SUBMODULE_OPEN: &str = "Open";
pub const JOB_INITIALISING_SUBMODULE: &str = "Initialising submodule";
pub const JOB_SYNCING_SUBMODULE_URL: &str = "Syncing submodule URL";
pub const JOB_UPDATING_SUBMODULE: &str = "Updating submodule";
pub const JOB_REMOVING_SUBMODULE: &str = "Removing submodule";
pub const SUBMODULE_INIT_FAILED: &str = "Could not initialise the submodule";
pub const SUBMODULE_SYNC_URL_FAILED: &str = "Could not sync the submodule URL";
pub const SUBMODULE_UPDATE_FAILED: &str = "Could not update the submodule";
pub const SUBMODULE_REMOVE_FAILED: &str = "Could not remove the submodule";
pub const REMOVE_SUBMODULE_TITLE: &str = "Remove this submodule?";
pub const REMOVE_SUBMODULE_WARNING: &str = "The local checkout and configuration entries are removed, which cannot be undone here. \
     Parent history is not rewritten.";

pub fn checkout_submodule_subject(path: &str, short_oid: &str) -> String {
    format!("{path} \u{2192} {short_oid}")
}

pub fn submodule_state_with_reason(state: &str, reason: &str) -> String {
    format!("{state}: {reason}")
}

pub use remove_subject as remove_submodule_subject;
pub const SUBMODULE_EMPTY: &str = "This repository has no submodules";
pub const SUBMODULE_PRESENT: &str = "Present";
pub const SUBMODULE_MISSING: &str = "Not checked out";
pub const SUBMODULE_EMPTY_DIRECTORY: &str = "Empty directory";
pub const SUBMODULE_NOT_REPOSITORY: &str = "Not a repository";
pub const SUBMODULE_REFUSED: &str = "Refused";
pub fn submodule_refused(reason: &str) -> String {
    format!("{SUBMODULE_REFUSED}: {reason}")
}
pub const SUBMODULE_UNREADABLE: &str = "Unreadable";
pub const SUBMODULE_UNDECLARED: &str = "Undeclared";
pub const SUBMODULE_ISSUE: &str = "Submodule issue";
pub const SUBMODULE_TRUNCATED: &str = "The submodule list was truncated";
pub const SUBMODULE_UNBORN_HEAD: &str = "Unborn HEAD";
pub const SUBMODULE_CLEAN: &str = "Clean";
const SUBMODULE_DIRTY: &str = "Dirty";
const DIRTY_MODIFIED: &str = "modified";
const DIRTY_STAGED: &str = "staged";
const DIRTY_UNTRACKED: &str = "untracked";
pub const SUBMODULE_DIRTY_UNKNOWN: &str = "Dirty state unknown";
pub const SUBMODULE_AVAILABLE: &str = "Available";
pub const SUBMODULE_FIELD_URL: &str = "URL";
pub const SUBMODULE_FIELD_RESOLVED: &str = "Resolves to";
pub const SUBMODULE_BASE_MISSING: &str = "no remote to resolve it against";
pub const SUBMODULE_FIELD_HEAD_PIN: &str = "HEAD pin";
pub const SUBMODULE_FIELD_INDEX_PIN: &str = "Index pin";
pub const SUBMODULE_FIELD_BASE: &str = "Base";
pub const SUBMODULE_FIELD_OURS: &str = "Ours";
pub const SUBMODULE_FIELD_THEIRS: &str = "Theirs";
pub const SUBMODULE_FIELD_PRESENCE: &str = "Presence";
pub const SUBMODULE_FIELD_CHECKOUT: &str = "Checkout";
pub const SUBMODULE_FIELD_WORKDIR: &str = "Checkout path";
pub const SUBMODULE_FIELD_CHILD_HEAD: &str = "Submodule HEAD";
pub const SUBMODULE_FIELD_MATCHES_HEAD: &str = "Matches HEAD pin";
pub const SUBMODULE_FIELD_MATCHES_INDEX: &str = "Matches index pin";
pub const SUBMODULE_FIELD_DIRTY: &str = "Dirty";
pub const SUBMODULE_ANSWER_YES: &str = "Yes";
pub const SUBMODULE_ANSWER_NO: &str = "No";
pub const SUBMODULE_NO_URL: &str = "No URL declared";
pub const SUBMODULE_URL_SANITISED: &str = "Sanitized for display";
pub const SUBMODULE_NO_STAGE: &str = "No stage recorded";
pub const SUBMODULE_DECLARED_NAME: &str = "Declared name";

pub fn declared_name(name: &str) -> String {
    format!("{SUBMODULE_DECLARED_NAME}: {name}")
}

pub const SUBMODULE_MODAL_CLOSE: &str = "Close";
pub const SUBMODULE_MODAL_FIND_PLACEHOLDER: &str = "Find by message, author or hash";
pub const SUBMODULE_HISTORY_NO_COMMITS: &str = "This submodule has no commits";
pub const SUBMODULE_HISTORY_NO_MATCH: &str = "No commit matches the filter";
pub const SUBMODULE_HISTORY_MORE: &str = "Load more commits";
pub const SUBMODULE_BADGE_CHECKED_OUT: &str = "Checked out";
pub const SUBMODULE_BADGE_HEAD_PIN: &str = "HEAD pin";
pub const SUBMODULE_BADGE_INDEX_PIN: &str = "Index pin";
pub const SUBMODULE_CHECKOUT_COMMIT: &str = "Check out commit";
pub const SUBMODULE_CHECKOUT_FAILED: &str = "Could not check out the submodule commit";
pub const SUBMODULE_REFS_FAILED: &str = "Could not load the branches and tags of the submodule";
pub const SUBMODULE_HISTORY_FAILED: &str = "Could not load the submodule history";
pub const JOB_CHECKING_OUT_SUBMODULE: &str = "Checking out submodule commit";
pub const JOB_LOADING_SUBMODULE_HISTORY: &str = "Loading submodule history";
pub const CHECKOUT_SUBMODULE_TITLE: &str = "Check out this commit?";
pub const CHECKOUT_SUBMODULE_WARNING: &str = "The submodule is detached at this commit. The parent repository records the change as an unstaged update.";
pub const SUBMODULE_FAILURE_NOT_REPOSITORY: &str = "it is not a Git repository";
pub const SUBMODULE_FAILURE_BARE: &str = "it is a bare repository";
pub const SUBMODULE_FAILURE_HEAD: &str = "its HEAD could not be read";
pub const SUBMODULE_FAILURE_INDEX: &str = "its index could not be read";
pub const SUBMODULE_SCHEME_HTTPS: &str = "HTTPS";
pub const SUBMODULE_SCHEME_HTTP: &str = "HTTP";
pub const SUBMODULE_SCHEME_SSH: &str = "SSH";
pub const SUBMODULE_SCHEME_GIT: &str = "Git";
pub const SUBMODULE_SCHEME_SCP: &str = "SSH (scp-like)";
pub const SUBMODULE_SCHEME_FILE: &str = "Local path";
pub const SUBMODULE_SCHEME_RELATIVE: &str = "Relative";
pub const PIN_PINNED: &str = "Pinned";
pub const PIN_ABSENT: &str = "No pin";
pub const PIN_UNAVAILABLE: &str = "Pin unavailable";
pub const PIN_CONFLICTED: &str = "Pin conflicted";
pub const PIN_NOT_GITLINK: &str = "Not a gitlink";

pub const HEALTH_EMPTY: &str = "No branch health report is available";
pub const HEALTH_NO_BASE: &str = "Check out a branch to compare against first";
pub const HEALTH_MERGED: &str = "Merged";
pub const HEALTH_STALE: &str = "Stale";
pub const HEALTH_DIVERGED: &str = "Diverged";
pub const HEALTH_CURRENT: &str = "Current";
pub const HEALTH_UNKNOWN: &str = "Unknown";
pub const HEALTH_PROTECTED: &str = "Protected";
pub const UNKNOWN_VALUE: &str = "\u{2014}";

pub const SUBTREE_EMPTY: &str = "No subtree history detected";
pub const SUBTREE_INCOMPLETE: &str =
    "Subtree history is incomplete; older commits may be unscanned or unreadable";
pub const SUBTREE_INCOMPLETE_BADGE: &str = "Incomplete history";
pub const SUBTREE_COPY_SPLIT: &str = "Copy split";
pub const SUBTREE_COPY_LAST_SYNC: &str = "Copy last sync";
pub const SUBTREE_SPLIT: &str = "Split commit";
pub const SUBTREE_LAST_SYNC: &str = "Last synced commit";
pub const SUBTREE_NONE: &str = "None recorded";
pub const SUBTREE_PULL: &str = "Pull";
pub const SUBTREE_PUSH: &str = "Push";
pub const JOB_PUSHING_SUBTREE: &str = "Pushing subtree";
pub const SUBTREE_PUSH_SKIPPED: &str = "The subtree push skipped history it could not verify";
pub const SUBTREE_PUSH_FAILED: &str = "Could not push the subtree";
pub const JOB_PULLING_SUBTREE: &str = "Pulling subtree";
pub const SUBTREE_PULL_FAILED: &str = "Could not pull the subtree";
pub const REFUSAL_NO_SUBTREE_REMOTE: &str = "No remote URL is recorded for this subtree";
pub const REFUSAL_NO_SPLIT_COMMIT: &str = "This subtree has no recorded split commit";
pub const REFUSAL_SUBTREE_INDEX: &str = "That subtree is no longer listed";
pub const REFUSAL_SUBTREE_SPEC: &str = "Enter the prefix and repository, and a ref without spaces";
pub const REFUSAL_SUBTREE_PUSH_BRANCH: &str = "Enter the branch to push the subtree to";
pub const SUBTREE_PREFIX_PLACEHOLDER: &str = "vendor/library";
pub const SUBTREE_REF_PLACEHOLDER: &str = "HEAD";
pub const SUBTREE_SQUASH: &str = "Squash history";
pub const JOB_ADDING_SUBTREE: &str = "Adding subtree";
pub const SUBTREE_ADD_FAILED: &str = "Could not add the subtree";

pub fn job_finished(job: &str) -> String {
    format!("{job} finished")
}

pub const REFUSAL_NAME_EMPTY: &str = "Enter a name first";
pub const REFUSAL_NAME_INVALID: &str = "The name must not contain path separators or leading dots";
pub const REFUSAL_NO_PARENT: &str = "The repository has no parent directory for a worktree";

pub const JOB_INSPECTING_SUBMODULE: &str = "Inspecting submodule";
pub const JOB_LOADING_BRANCH_HEALTH: &str = "Loading branch health";
pub const JOB_ADDING_WORKTREE: &str = "Adding worktree";
pub const JOB_REMOVING_WORKTREE: &str = "Removing worktree";
pub const JOB_LOCKING_WORKTREE: &str = "Locking worktree";
pub const JOB_UNLOCKING_WORKTREE: &str = "Unlocking worktree";
pub const JOB_PRUNING_WORKTREES: &str = "Pruning worktrees";
pub const JOB_REMOVING_WORKTREE_WITH_BRANCH: &str = "Removing worktree and branch";
pub const JOB_BREAKING_LEASE: &str = "Stopping agent";
pub const JOB_LOADING_LEASES: &str = "Loading agent leases";
pub const JOB_SAVING_STASH: &str = "Saving stash";
pub const JOB_APPLYING_STASH: &str = "Applying stash";
pub const JOB_DROPPING_STASH: &str = "Dropping stash";

pub const SUBMODULE_INSPECT_FAILED: &str = "Could not inspect the submodule";
pub const BRANCH_HEALTH_LOAD_FAILED: &str = "Could not load branch health";
pub const WORKTREE_ADD_FAILED: &str = "Could not add the worktree";
pub const WORKTREE_REMOVE_FAILED: &str = "Could not remove the worktree";
pub const WORKTREE_LOCK_FAILED: &str = "Could not lock the worktree";
pub const WORKTREE_UNLOCK_FAILED: &str = "Could not unlock the worktree";
pub const WORKTREES_PRUNE_FAILED: &str = "Could not prune the worktrees";
pub const MANAGEMENT_NEEDS_ATTENTION: &str = "Cleanup left items that need attention";
pub const WORKTREE_REMOVE_WITH_BRANCH_FAILED: &str = "Could not remove the worktree and branch";
pub const LEASE_BREAK_FAILED: &str = "Could not stop the agent";
pub const REFUSAL_WORKTREE_MISSING: &str = "That worktree is no longer listed";
pub const WORKTREE_ROW_CHANGED: &str = "The worktree list changed; select the worktree again";
pub const WORKTREE_LEASE_REFUSAL: &str =
    "The worktree is reserved by an agent or its lease status is unconfirmed";
pub const LEASES_LOAD_FAILED: &str = "Could not read the agent leases";
pub const STASH_SAVE_FAILED: &str = "Could not save the stash";
pub const STASH_APPLY_FAILED: &str = "Could not apply the stash";
pub const STASH_DROP_FAILED: &str = "Could not drop the stash";

pub fn stash_label(index: usize, message: &str) -> String {
    format!("{}: {message}", super::stash_ref(index))
}

pub fn drop_subject(label: &str) -> String {
    format!("{STASH_DROP} {label}")
}

pub fn remove_subject(path: &str) -> String {
    format!("{ACTION_REMOVE} {path}")
}

pub fn cleanup_recovery_line(path: &str, detail: Option<&str>, recovery: &[String]) -> String {
    let line = match detail {
        Some(detail) => format!("{path}: {detail}"),
        None => path.to_owned(),
    };
    if recovery.is_empty() { line } else { format!("{line} ({})", recovery.join(" ")) }
}

pub fn lease_detail(owner: &str, task_id: &str) -> String {
    format!("{owner} / {task_id}")
}

pub fn age_days(days: u64) -> String {
    format!("{days}d")
}

pub const HEALTH_REMOVE: &str = "Remove branch";
pub const HEALTH_REMOVE_SELECTED: &str = "Remove selected";
pub const HEALTH_SELECT: &str = "Select";
pub const HEALTH_DESELECT: &str = "Deselect";
pub const HEALTH_OPEN_GRAPH: &str = "Open in graph";
pub const HEALTH_NO_TIP: &str = "This branch has no tip commit to show";
pub const HEALTH_BASE_UNKNOWN: &str = "The base branch is not a local branch";
pub const MANAGEMENT_REFRESH: &str = "Refresh";
pub const HEALTH_CONTROLS: &str = "Cleanup";
pub const HEALTH_DAYS_PLACEHOLDER: &str = "1 to 3650";
pub const FIELD_NAME: &str = "Name";
pub const FIELD_DOCUMENT: &str = "Document";
pub const FIELD_REMOTE: &str = "Remote";
pub const FIELD_MESSAGE: &str = "Message";
pub const FIELD_URL: &str = "URL";
pub const FIELD_PREFIX: &str = "Prefix";
pub const FIELD_REPOSITORY: &str = "Repository";
pub const FIELD_REF: &str = "Ref";
pub const FIELD_STALE_DAYS: &str = "Stale after (days)";
pub const HEALTH_DAYS_APPLY: &str = "Set stale days";
pub const REFUSAL_NO_REMOVABLE_SELECTION: &str = "No selected branch can be removed any more";
pub const REFUSAL_STALE_DAYS: &str = "Enter a whole number of days from 1 to 3650";
pub const REMOVE_BRANCHES_TITLE: &str = "Remove the selected branches?";

pub fn health_base(name: &str) -> String {
    format!("Base {name}")
}

pub fn health_stale_after(days: u32) -> String {
    format!("Stale after {days}d")
}

pub fn health_eligible(count: usize) -> String {
    format!("{count} eligible")
}

pub const HEALTH_NOTHING_TO_CLEAN: &str = "Nothing to clean up";
pub const HEALTH_NOTHING_TO_CLEAN_HINT: &str =
    "Protected and checked out branches remain visible below.";
pub const HEALTH_BLOCKER_LEASE: &str = "repository mutation lease held by another operation";
pub const HEALTH_BLOCKER_LOCKED: &str = "worktree locked by an agent";

pub fn health_skipped_busy(name: &str, blocker: &str) -> String {
    format!("Skipped {name}: {blocker}")
}

pub fn health_selected(count: usize) -> String {
    format!("{count} selected")
}

pub const HEALTH_COLUMN_STATUS: &str = "Status";
pub const HEALTH_COLUMN_AGE: &str = "Age";
pub const HEALTH_COLUMN_AHEAD: &str = "Ahead";
pub const HEALTH_COLUMN_BEHIND: &str = "Behind";
pub const HEALTH_COLUMN_DEBT: &str = "Debt";

pub fn remove_branches_subject(count: usize) -> String {
    format!("{HEALTH_REMOVE_SELECTED} ({count})")
}
pub const JOB_REMOVING_BRANCH: &str = "Removing branch";
pub const BRANCH_REMOVE_FAILED: &str = "Could not remove the branch";
pub const REMOVE_WORKTREE_TITLE: &str = "Remove this worktree?";
pub const REMOVE_WORKTREE_WARNING: &str = super::discard::DISCARD_WORKTREE_WARNING;
pub const REMOVE_WORKTREE_BRANCH_TITLE: &str = "Remove this worktree and its branch?";
pub const REMOVE_WORKTREE_BRANCH_WARNING: &str = super::discard::DISCARD_WORKTREE_BRANCH_WARNING;
pub const PRUNE_TITLE: &str = "Prune stale worktree registrations?";
pub const PRUNE_WARNING: &str =
    "Pruning applies to all stale registrations in the repository. Eligible paths:";
pub const LEASE_BREAK_TITLE: &str = "Stop this agent?";
pub const LEASE_BREAK_WARNING: &str =
    "The agent is fenced from the worktree. The worktree stays reserved until the lease ends.";
pub const DROP_STASH_TITLE: &str = "Drop this stash?";
pub const DROP_STASH_WARNING: &str =
    "The stash entry is removed. Undo brings it back for up to 30 days.";
pub const REMOVE_BRANCH_TITLE: &str = "Remove this branch?";
pub const REMOVE_BRANCH_WARNING: &str = super::discard::DISCARD_BRANCH_WARNING;

pub fn remove_branch_subject(name: &str) -> String {
    format!("{HEALTH_REMOVE} {name}")
}

pub fn dirty_unknown(reason: shared_types::SubmoduleDirtyUnknown) -> String {
    use shared_types::SubmoduleDirtyUnknown as Reason;
    let text = match reason {
        Reason::IndexTooLarge => "index too large",
        Reason::HeadTreeBudgetExhausted => "HEAD tree too large",
        Reason::WorktreeBudgetExhausted => "worktree too large",
        Reason::TimeBudgetExhausted => "scan timed out",
        Reason::ContentFiltersUnsupported => "content filters unsupported",
        Reason::ContentBudgetExhausted => "content budget exhausted",
        Reason::FileTooLarge => "file too large",
        Reason::IgnoreBudgetExhausted => "ignore budget exhausted",
        Reason::UnsupportedIgnoreRules => "ignore rules unsupported",
        Reason::NestedChildOutOfScope => "nested submodule out of scope",
        Reason::FilemodeUnsupported => "file mode unsupported",
        Reason::PathNotUtf8 => "path is not UTF-8",
        Reason::PathRefused => "path refused",
        Reason::ScanFailed => "scan failed",
    };
    format!("{SUBMODULE_DIRTY_UNKNOWN} \u{b7} {text}")
}

pub fn dirty_counts(modified: u32, staged: u32, untracked: u32) -> String {
    let parts: Vec<String> =
        [(modified, DIRTY_MODIFIED), (staged, DIRTY_STAGED), (untracked, DIRTY_UNTRACKED)]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, word)| format!("{count} {word}"))
            .collect();
    if parts.is_empty() {
        return SUBMODULE_DIRTY.to_owned();
    }
    parts.join(LIST_SEPARATOR)
}

pub const JOB_PREVIEWING_REMOVAL: &str = "Calculating what the removal affects";
pub const JOB_CHECKING_REMOTE: &str = "Checking whether this rewrites published commits";
pub const REMOVAL_PREVIEW_FAILED: &str = "The consequences could not be calculated";
pub const CONSEQUENCE_DISCARDED_COMMITS: &str = "Commits discarded";
pub const CONSEQUENCE_DELETED_REFS: &str = "Refs deleted";
pub const CONSEQUENCE_DISCARDED_PATHS: &str = "Paths to discard";
pub const CONSEQUENCE_CHANGED_PATHS: &str = "Paths this operation will change";
pub const CONSEQUENCE_REMOVED_WORKTREES: &str = "Worktrees removed";
pub const CONSEQUENCE_TRUNCATED: &str =
    "The engine capped this list. More is affected than is shown here.";
pub const CONSEQUENCE_BLOCKERS_HEADING: &str = "This operation cannot proceed:";
pub const BLOCKER_WORKTREE_IS_CURRENT: &str = "This is the current worktree and cannot be removed.";
pub const BLOCKER_WORKTREE_LOCKED: &str = "The worktree is locked. Unlock it before removing it.";
pub const BLOCKER_DIRTY_WORKTREE: &str = "The worktree has uncommitted changes.";

pub fn blocker_nested_repository(path: &str, reason: &impl std::fmt::Display) -> String {
    format!("The worktree contains a nested repository at {path}: {reason}.")
}

pub fn consequence_heading(label: &str, count: usize) -> String {
    format!("{label}: {count}")
}

pub fn consequence_commit(oid: &str, summary: &str) -> String {
    format!("{oid} {summary}")
}

pub const LOSS_CHECK_PENDING: &str = "Checking what would be lost…";
pub const LOSS_CHECK_UNKNOWN: &str = "What would be lost could not be checked.";

pub fn blocker_merge_unknown(branch_name: &str) -> String {
    format!("Branch {branch_name} is not known to be merged")
}

pub const WORKTREE_BRANCH_HELD_HERE: &str = "The branch is already checked out in this worktree.";

pub fn worktree_branch_held_by_missing(path: &str) -> String {
    format!(
        "The branch is still held by the worktree at {path}, whose folder is gone. \
         Use Prune stale, then create it again."
    )
}

pub fn blocker_checked_out_elsewhere(worktree_path: &str) -> String {
    format!("The branch is checked out in another worktree at {worktree_path}.")
}

pub fn blocker_unmerged(branch_name: &str, checked_ref: &str) -> String {
    format!(
        "{branch_name} is not merged into {checked_ref}. Merge it first, or remove only the \
         worktree and keep the branch."
    )
}

pub fn blocker_outside_rewritable_range(oid: &str) -> String {
    format!("{oid} lies outside the range this operation can rewrite.")
}

pub fn blocker_merge_commit(oid: &str) -> String {
    format!("{oid} is a merge commit, which this operation does not support.")
}
pub const PRUNE_WORKTREES_NEXT_STEP: &str = "Use Prune worktrees.";

pub const SUBMODULES_LEFT_GROUP: &str = "submodules-left";
pub const SUBMODULES_CHANGED: &str =
    "Submodules changed meanwhile, so not all of them were updated.";

pub fn submodules_left(behind: &[String], alone: &[String]) -> Option<String> {
    let parts: Vec<String> = [
        ("Submodules stayed at their earlier commit", behind),
        ("Submodules not at the recorded commit, left as they are", alone),
    ]
    .into_iter()
    .filter(|(_, paths)| !paths.is_empty())
    .map(|(lead, paths)| format!("{lead}: {}", paths.join(", ")))
    .collect();
    (!parts.is_empty()).then(|| parts.join(". "))
}

pub fn submodule_address_unresolved(remote: &str) -> String {
    format!("could not be resolved against the remote {remote}")
}
