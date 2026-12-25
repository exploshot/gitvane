use git2::{Commit, Oid, Repository, Tree};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::atomic_write;
use crate::commit_message::conflict_comment;
use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, RawIdentity,
    comment_string, commit_index,
};
use crate::operation_state::{WorktreeRef, remove_worktree_ref, write_worktree_ref};
use crate::repository::git_err;
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, TreeMerge, apply_merge, merge_trees};

use super::messages;
use super::{StepAction, StepOptions, StepResult, step_worktree_ref};

const OPERATION: &str = "sequencer_pick";
const MERGE_MSG_FILE: &str = "MERGE_MSG";
const COMMIT_EDITMSG_FILE: &str = "COMMIT_EDITMSG";
const PICK_REQUIRES_SINGLE_PARENT: &str = "cherry-pick requires a non-merge commit";
const REVERT_MAINLINE_REQUIRED: &str = "revert of a merge commit requires a mainline parent";
const REVERT_MAINLINE_INVALID: &str = "mainline parent index is out of range";
const KNOWN_OPTION_KEYS: &[&str] = &[
    "record-origin",
    "signoff",
    "mainline",
    "no-commit",
    "edit",
    "strategy",
    "strategy-option",
    "allow-empty",
    "allow-empty-message",
    "keep-redundant-commits",
    "drop-redundant-commits",
    "gpg-sign",
    "allow-ff",
];
const KNOWN_STRATEGIES: &[&str] = &["ort", "recursive", "resolve"];

#[derive(Default)]
pub(crate) struct SequencerOptions {
    pub(crate) record_origin: bool,
    pub(crate) signoff: bool,
    pub(crate) mainline: Option<u32>,
    pub(crate) no_commit: bool,
    pub(crate) allow_empty: bool,
    pub(crate) drop_redundant_commits: bool,
    pub(crate) allow_ff: bool,
    pub(crate) merge_options: crate::merge_options::MergeOptions,
}

fn unsupported_option(key: &str) -> Error {
    Error::Validation { reason: format!("unsupported cherry-pick/revert option: {key}") }
}

fn unsupported_strategy(name: &str) -> Error {
    Error::Validation { reason: format!("unsupported merge strategy: {name}") }
}

fn invalid_option_value(key: &str) -> Error {
    Error::Validation { reason: format!("invalid value for cherry-pick/revert option: {key}") }
}

fn entry_value(entry: &git2::ConfigEntry<'_>) -> Result<String, Error> {
    if !entry.has_value() {
        return Ok("true".to_owned());
    }
    entry.value().map(str::to_owned).map_err(|error| git_err(OPERATION, error))
}

fn optional_bool(config: &git2::Config, key: &str) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn optional_string(config: &git2::Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn optional_mainline(config: &git2::Config) -> Result<Option<u32>, Error> {
    match config.get_i32("options.mainline") {
        Ok(value) => u32::try_from(value).map(Some).map_err(|_| invalid_option_value("mainline")),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) fn read_sequencer_options(repo: &Repository) -> Result<SequencerOptions, Error> {
    let path = repo.path().join("sequencer").join("opts");
    if !path.is_file() {
        return Ok(SequencerOptions::default());
    }
    let config = git2::Config::open(&path).map_err(|error| git_err(OPERATION, error))?;
    {
        let mut entries =
            config.entries(Some("^options\\.")).map_err(|error| git_err(OPERATION, error))?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|error| git_err(OPERATION, error))?;
            let name = entry.name().map_err(|error| git_err(OPERATION, error))?;
            let key = name.strip_prefix("options.").unwrap_or(name);
            if !KNOWN_OPTION_KEYS.contains(&key) {
                return Err(unsupported_option(key));
            }
        }
    }
    let strategy = optional_string(&config, "options.strategy")?;
    if let Some(name) = &strategy
        && !KNOWN_STRATEGIES.contains(&name.as_str())
    {
        return Err(unsupported_strategy(name));
    }
    let mut strategy_option_tokens = Vec::new();
    {
        let mut entries = config
            .entries(Some("^options\\.strategy-option$"))
            .map_err(|error| git_err(OPERATION, error))?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|error| git_err(OPERATION, error))?;
            strategy_option_tokens.push(entry_value(entry)?);
        }
    }
    let merge_options = if strategy_option_tokens.is_empty() {
        crate::merge_options::MergeOptions::default()
    } else {
        crate::merge_options::parse_strategy_options(strategy_option_tokens.join(" ").as_bytes())?
    };
    Ok(SequencerOptions {
        record_origin: optional_bool(&config, "options.record-origin")?,
        signoff: optional_bool(&config, "options.signoff")?,
        mainline: optional_mainline(&config)?,
        no_commit: optional_bool(&config, "options.no-commit")?,
        allow_empty: optional_bool(&config, "options.allow-empty")?
            || optional_bool(&config, "options.keep-redundant-commits")?,
        drop_redundant_commits: optional_bool(&config, "options.drop-redundant-commits")?,
        allow_ff: optional_bool(&config, "options.allow-ff")?,
        merge_options,
    })
}

struct StepTrees<'repo> {
    ours: Tree<'repo>,
    theirs: Tree<'repo>,
    base: Tree<'repo>,
    theirs_label: String,
    base_label: String,
}

pub(crate) fn run_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    oid: Oid,
    options: StepOptions<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<StepResult, Error> {
    checkpoint()?;
    let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
    let head_commit = current_head_commit(repo)?;
    let trees = step_trees(&head_commit, &commit, &options.action)?;
    let worktree_ref = step_worktree_ref(&options.action);
    write_worktree_ref(repo, policy, worktree_ref, oid)?;
    if trees.ours.id() == trees.theirs.id() {
        if options.allow_empty {
            return commit_empty_step(repo, policy, &commit, &head_commit, &options);
        }
        pause_as_empty(repo, policy, trees.ours.id(), &commit, &options.action)?;
        return Ok(StepResult::Empty { oid });
    }
    let merged = if options.allow_fast_forward && trees.ours.id() == trees.base.id() {
        TreeMerge { tree: trees.theirs.id(), conflicts: Vec::new(), messages: Vec::new() }
    } else {
        let request = MergeRequest {
            base: MergeBase::Tree { tree: trees.base.id(), label: trees.base_label.clone() },
            ours: MergeSide { tree: trees.ours.id(), label: "HEAD".to_owned() },
            theirs: MergeSide { tree: trees.theirs.id(), label: trees.theirs_label.clone() },
            options: options.merge_options.clone(),
        };
        // A refusal here (e.g. an untracked file in the way) must leave no
        // CHERRY_PICK_HEAD/REVERT_HEAD behind: git never writes one either
        // when nothing changed yet (NGG-4248 review D8).
        match merge_trees(repo, policy, &request, checkpoint) {
            Ok(merged) => merged,
            Err(error) => return Err(abandon_step(repo, policy, worktree_ref, error)),
        }
    };
    if let Err(error) = apply_merge(
        repo,
        policy,
        head_commit.id(),
        &merged,
        crate::tree_switch::IgnoredFiles::Overwrite,
    ) {
        return Err(abandon_step(repo, policy, worktree_ref, error));
    }
    if !merged.conflicts.is_empty() {
        let paths: Vec<Vec<u8>> =
            merged.conflicts.iter().map(|conflict| conflict.path.clone()).collect();
        let mut message = step_message(&commit, &options.action)?;
        let comment = conflict_comment_char(repo, &message)?;
        message.extend(conflict_comment(&paths, &comment));
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Conflict { oid, paths });
    }
    if merged.tree == head_commit.tree_id() {
        if options.allow_empty {
            return commit_empty_step(repo, policy, &commit, &head_commit, &options);
        }
        if options.drop_empty {
            remove_worktree_ref(repo, policy, worktree_ref)?;
        } else {
            pause_as_empty(repo, policy, merged.tree, &commit, &options.action)?;
        }
        return Ok(StepResult::Empty { oid });
    }
    if !options.commit {
        let message = step_message(&commit, &options.action)?;
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Skipped);
    }
    let draft = step_commit_draft(repo, policy, &commit, &head_commit, &options)?;
    let written = commit_index(repo, policy, draft)?;
    Ok(StepResult::Committed(written.oid))
}

fn commit_empty_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commit: &Commit<'_>,
    head_commit: &Commit<'_>,
    options: &StepOptions<'_>,
) -> Result<StepResult, Error> {
    if !options.commit {
        let message = step_message(commit, &options.action)?;
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Skipped);
    }
    let mut draft = step_commit_draft(repo, policy, commit, head_commit, options)?;
    draft.allow_empty = true;
    let written = commit_index(repo, policy, draft)?;
    Ok(StepResult::Committed(written.oid))
}

fn abandon_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    worktree_ref: WorktreeRef,
    error: Error,
) -> Error {
    if let Err(cleanup) = remove_worktree_ref(repo, policy, worktree_ref) {
        tracing::warn!(%cleanup, "sequencer head cleanup failed after a refused step");
    }
    error
}

fn conflict_comment_char(repo: &Repository, message: &[u8]) -> Result<String, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    comment_string(&config, message)
}

fn current_head_commit(repo: &Repository) -> Result<Commit<'_>, Error> {
    repo.head().and_then(|head| head.peel_to_commit()).map_err(|error| git_err(OPERATION, error))
}

fn step_trees<'repo>(
    head_commit: &Commit<'repo>,
    commit: &Commit<'repo>,
    action: &StepAction,
) -> Result<StepTrees<'repo>, Error> {
    let ours = head_commit.tree().map_err(|error| git_err(OPERATION, error))?;
    match action {
        StepAction::Pick => {
            if commit.parent_count() != 1 {
                return Err(Error::Validation { reason: PICK_REQUIRES_SINGLE_PARENT.to_owned() });
            }
            let parent = commit.parent(0).map_err(|error| git_err(OPERATION, error))?;
            Ok(StepTrees {
                ours,
                theirs: commit.tree().map_err(|error| git_err(OPERATION, error))?,
                base: parent.tree().map_err(|error| git_err(OPERATION, error))?,
                theirs_label: messages::commit_label(commit)?,
                base_label: messages::parent_label(commit)?,
            })
        }
        StepAction::Revert { mainline } => {
            let parent = revert_mainline_parent(commit, *mainline)?;
            Ok(StepTrees {
                ours,
                theirs: parent.tree().map_err(|error| git_err(OPERATION, error))?,
                base: commit.tree().map_err(|error| git_err(OPERATION, error))?,
                theirs_label: messages::parent_label(commit)?,
                base_label: messages::commit_label(commit)?,
            })
        }
    }
}

fn revert_mainline_parent<'repo>(
    commit: &Commit<'repo>,
    mainline: u32,
) -> Result<Commit<'repo>, Error> {
    let parent_count = commit.parent_count();
    if mainline == 0 {
        if parent_count != 1 {
            return Err(Error::Validation { reason: REVERT_MAINLINE_REQUIRED.to_owned() });
        }
        return commit.parent(0).map_err(|error| git_err(OPERATION, error));
    }
    let index = usize::try_from(mainline - 1)
        .map_err(|_| Error::Validation { reason: REVERT_MAINLINE_INVALID.to_owned() })?;
    if index >= parent_count {
        return Err(Error::Validation { reason: REVERT_MAINLINE_INVALID.to_owned() });
    }
    commit.parent(index).map_err(|error| git_err(OPERATION, error))
}

fn step_message(commit: &Commit<'_>, action: &StepAction) -> Result<Vec<u8>, Error> {
    match action {
        StepAction::Pick => Ok(commit.message_bytes().to_vec()),
        StepAction::Revert { mainline } => {
            let parent = if commit.parent_count() > 1 {
                Some(revert_mainline_parent(commit, *mainline)?)
            } else {
                None
            };
            messages::revert_message(commit, parent.as_ref())
        }
    }
}

fn sequenced_message(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commit: &Commit<'_>,
    options: &StepOptions<'_>,
) -> Result<Vec<u8>, Error> {
    let mut message = step_message(commit, &options.action)?;
    let mut has_trailer = false;
    if options.record_origin && matches!(options.action, StepAction::Pick) {
        message = with_trailing_newline(message);
        message.push(b'\n');
        message.extend(format!("(cherry picked from commit {})\n", commit.id()).into_bytes());
        has_trailer = true;
    }
    if options.signoff {
        let signature = crate::caller_config::signature(repo, policy, false)
            .map_err(|error| git_err(OPERATION, error))?;
        let identity = RawIdentity::from_signature(&signature);
        message = with_trailing_newline(message);
        if !has_trailer {
            message.push(b'\n');
        }
        message.extend(b"Signed-off-by: ");
        message.extend(&identity.name);
        message.extend(b" <");
        message.extend(&identity.email);
        message.extend(b">\n");
    }
    Ok(message)
}

fn step_commit_draft<'a>(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commit: &Commit<'_>,
    head_commit: &Commit<'_>,
    options: &StepOptions<'a>,
) -> Result<CommitRequestDraft<'a>, Error> {
    let message = sequenced_message(repo, policy, commit, options)?;
    let (kind, author) = match options.action {
        StepAction::Pick => (CommitKind::Pick, Some(RawIdentity::from_signature(&commit.author()))),
        StepAction::Revert { .. } => (CommitKind::Revert, None),
    };
    let mut reflog = format!("{}: ", options.reflog).into_bytes();
    reflog.extend_from_slice(&crate::commit_message::reflog_subject(&message));
    Ok(CommitRequestDraft {
        kind,
        parents: vec![head_commit.id()],
        author,
        committer_date: None,
        message,
        clean_up: CleanUp::Whitespace,
        hooks: HookPolicy {
            pre: None,
            prepare: Some(PrepareSource::Message),
            commit_msg: false,
            post_commit: true,
        },
        allow_empty: false,
        reflog,
    })
}

fn write_merge_message(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(MERGE_MSG_FILE);
    atomic_write::publish(&path, message, false).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn write_commit_editmsg(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(COMMIT_EDITMSG_FILE);
    atomic_write::publish(&path, message, false).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn with_trailing_newline(message: Vec<u8>) -> Vec<u8> {
    let mut message = message;
    if !message.ends_with(b"\n") {
        message.push(b'\n');
    }
    message
}

fn pause_as_empty(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
    commit: &Commit<'_>,
    action: &StepAction,
) -> Result<(), Error> {
    write_worktree_ref(repo, policy, crate::operation_state::WorktreeRef::AutoMerge, tree)?;
    let message = with_trailing_newline(step_message(commit, action)?);
    write_merge_message(repo, &message)?;
    write_commit_editmsg(repo, &message)
}
