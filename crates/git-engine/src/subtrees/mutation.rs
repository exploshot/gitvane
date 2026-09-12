use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use git2::build::{CheckoutBuilder, TreeUpdateBuilder};
use git2::{
    Commit, ErrorCode, FetchOptions, FileMode, Index, MergeOptions, Oid, RemoteCallbacks,
    RemoteRedirect, Repository, StatusOptions, Tree,
};
use shared_errors::{Error, SubtreeMutationRefusal};
use shared_types::{SubmoduleIssueReason, SubtreeEntry};

use crate::repository::{git_err, open_repository};
use crate::submodules::gitmodules::sanitized_url;

const ADD_OPERATION: &str = "add_subtree";
const PULL_OPERATION: &str = "pull_subtree";
const HEAD_REF: &str = "HEAD";
const FETCH_HEAD_REF: &str = "FETCH_HEAD";
const GITMODULES_FILE: &str = ".gitmodules";
const GITMODULES_PATH_KEY: &str = "path";
const CHILD_GLOB_SUFFIX: &str = "/**";
const FETCH_TIME_BUDGET: Duration = Duration::from_secs(60);
const FETCH_TIMED_OUT_REASON: &str = "subtree fetch exceeded its time budget";
const NON_UTF8_CONFLICT_PATH: &str = "conflicted path is not UTF-8";
const NO_REFLOG_MESSAGE: Option<&str> = None;
const DIR_TRAILER_PREFIX: &str = "git-subtree-dir:";
const SPLIT_TRAILER_PREFIX: &str = "git-subtree-split:";
const MAINLINE_TRAILER_PREFIX: &str = "git-subtree-mainline:";

pub fn add_subtree(
    repo_path: &str,
    prefix: &str,
    remote_url: &str,
    git_ref: &str,
    squash: bool,
) -> Result<SubtreeEntry, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(ADD_OPERATION, prefix, &repo)?;
    let head = existing_head_commit(ADD_OPERATION, prefix, &repo)?;
    let head_tree = head.tree().map_err(|err| git_err(ADD_OPERATION, err))?;
    let prefix_path = validated_prefix(ADD_OPERATION, prefix)?;
    require_prefix_absent(ADD_OPERATION, prefix, &head_tree, &prefix_path)?;
    require_prefix_not_submodule(ADD_OPERATION, prefix, &repo, &head_tree)?;
    require_clean_at_prefix(ADD_OPERATION, prefix, &repo)?;
    let url = validated_remote_url(ADD_OPERATION, prefix, remote_url)?;
    let git_ref = validated_git_ref(ADD_OPERATION, prefix, git_ref)?;
    let fetched = fetch_anonymous(ADD_OPERATION, &repo, &url, git_ref)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(ADD_OPERATION, err))?;

    let new_tree_oid =
        grafted_tree(ADD_OPERATION, &repo, &head_tree, &prefix_path, fetched_tree.id())?;
    let new_tree = repo.find_tree(new_tree_oid).map_err(|err| git_err(ADD_OPERATION, err))?;

    let signature = repo
        .signature()
        .map_err(|_| refused(ADD_OPERATION, prefix, SubtreeMutationRefusal::MissingIdentity))?;
    let mainline_oid = if squash { None } else { Some(head.id()) };
    let message = subtree_message(ADD_SUBJECT_PREFIX, prefix, fetched.id(), mainline_oid);
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    checkout_scoped(ADD_OPERATION, &repo, &new_tree, prefix)?;
    let commit_oid = repo
        .commit(Some(HEAD_REF), &signature, &signature, &message, &new_tree, &parents)
        .map_err(|err| git_err(ADD_OPERATION, err))?;

    Ok(SubtreeEntry {
        prefix: prefix.to_string(),
        split_commit: Some(fetched.id().to_string()),
        mainline_commit: mainline_oid.map(|oid| oid.to_string()),
        remote_hint: Some(url),
        last_sync_commit: commit_oid.to_string(),
    })
}

pub fn pull_subtree(
    repo_path: &str,
    prefix: &str,
    remote_url: &str,
    git_ref: &str,
    squash: bool,
) -> Result<SubtreeEntry, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(PULL_OPERATION, prefix, &repo)?;
    let head = existing_head_commit(PULL_OPERATION, prefix, &repo)?;
    let head_tree = head.tree().map_err(|err| git_err(PULL_OPERATION, err))?;
    let prefix_path = validated_prefix(PULL_OPERATION, prefix)?;
    require_prefix_present(PULL_OPERATION, prefix, &head_tree, &prefix_path)?;
    require_clean_at_prefix(PULL_OPERATION, prefix, &repo)?;
    let previous = previous_subtree_entry(PULL_OPERATION, prefix, repo_path)?;
    let previous_split = previous
        .split_commit
        .as_deref()
        .ok_or_else(|| refused(PULL_OPERATION, prefix, SubtreeMutationRefusal::NoPriorSubtree))?;
    let previous_split_oid =
        Oid::from_str(previous_split).map_err(|err| git_err(PULL_OPERATION, err))?;
    let previous_split_tree = repo
        .find_commit(previous_split_oid)
        .and_then(|commit| commit.tree())
        .map_err(|err| git_err(PULL_OPERATION, err))?;

    let url = validated_remote_url(PULL_OPERATION, prefix, remote_url)?;
    let git_ref = validated_git_ref(PULL_OPERATION, prefix, git_ref)?;
    let fetched = fetch_anonymous(PULL_OPERATION, &repo, &url, git_ref)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(PULL_OPERATION, err))?;

    let ancestor_tree_oid =
        grafted_tree(PULL_OPERATION, &repo, &head_tree, &prefix_path, previous_split_tree.id())?;
    let ancestor_tree =
        repo.find_tree(ancestor_tree_oid).map_err(|err| git_err(PULL_OPERATION, err))?;
    let theirs_tree_oid =
        grafted_tree(PULL_OPERATION, &repo, &head_tree, &prefix_path, fetched_tree.id())?;
    let theirs_tree =
        repo.find_tree(theirs_tree_oid).map_err(|err| git_err(PULL_OPERATION, err))?;

    let merge_options = MergeOptions::new();
    let mut index = repo
        .merge_trees(&ancestor_tree, &head_tree, &theirs_tree, Some(&merge_options))
        .map_err(|err| git_err(PULL_OPERATION, err))?;
    if index.has_conflicts() {
        return Err(Error::SubtreeMergeConflict {
            prefix: prefix.to_string(),
            paths: conflict_paths(PULL_OPERATION, &index)?,
        });
    }
    let merged_tree_oid = index.write_tree_to(&repo).map_err(|err| git_err(PULL_OPERATION, err))?;
    let merged_tree =
        repo.find_tree(merged_tree_oid).map_err(|err| git_err(PULL_OPERATION, err))?;

    let signature = repo
        .signature()
        .map_err(|_| refused(PULL_OPERATION, prefix, SubtreeMutationRefusal::MissingIdentity))?;
    let mainline_oid = if squash { None } else { Some(head.id()) };
    let message = subtree_message(PULL_SUBJECT_PREFIX, prefix, fetched.id(), mainline_oid);
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    checkout_scoped(PULL_OPERATION, &repo, &merged_tree, prefix)?;
    let commit_oid = repo
        .commit(Some(HEAD_REF), &signature, &signature, &message, &merged_tree, &parents)
        .map_err(|err| git_err(PULL_OPERATION, err))?;

    Ok(SubtreeEntry {
        prefix: prefix.to_string(),
        split_commit: Some(fetched.id().to_string()),
        mainline_commit: mainline_oid.map(|oid| oid.to_string()),
        remote_hint: Some(url),
        last_sync_commit: commit_oid.to_string(),
    })
}

const ADD_SUBJECT_PREFIX: &str = "Add";
const PULL_SUBJECT_PREFIX: &str = "Merge";

fn subtree_message(
    subject: &str,
    prefix: &str,
    fetched_oid: Oid,
    mainline_oid: Option<Oid>,
) -> String {
    let mut message = format!("{subject} '{prefix}/' from commit '{fetched_oid}'\n\n");
    message.push_str(&format!("{DIR_TRAILER_PREFIX} {prefix}\n"));
    if let Some(mainline_oid) = mainline_oid {
        message.push_str(&format!("{MAINLINE_TRAILER_PREFIX} {mainline_oid}\n"));
    }
    message.push_str(&format!("{SPLIT_TRAILER_PREFIX} {fetched_oid}\n"));
    message
}

fn refused(operation: &'static str, prefix: &str, reason: SubtreeMutationRefusal) -> Error {
    Error::SubtreeMutationRefused { operation, prefix: prefix.to_string(), reason }
}

fn require_clean_operation(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<(), Error> {
    if crate::validation::repository_operation_in_progress(repo) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::OperationInProgress));
    }
    Ok(())
}

fn existing_head_commit<'repo>(
    operation: &'static str,
    prefix: &str,
    repo: &'repo Repository,
) -> Result<Commit<'repo>, Error> {
    match repo.head() {
        Ok(head) => head.peel_to_commit().map_err(|err| git_err(operation, err)),
        Err(err) if err.code() == ErrorCode::UnbornBranch => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::UnbornHead))
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn validated_prefix(operation: &'static str, prefix: &str) -> Result<PathBuf, Error> {
    if prefix.is_empty() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixEscapesRoot));
    }
    let candidate = Path::new(prefix);
    if candidate.is_absolute() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixAbsolute));
    }
    for component in candidate.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixEscapesRoot));
        }
    }
    Ok(candidate.to_path_buf())
}

fn require_prefix_absent(
    operation: &'static str,
    prefix: &str,
    head_tree: &Tree<'_>,
    prefix_path: &Path,
) -> Result<(), Error> {
    match head_tree.get_path(prefix_path) {
        Ok(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixAlreadyExists)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn require_prefix_present(
    operation: &'static str,
    prefix: &str,
    head_tree: &Tree<'_>,
    prefix_path: &Path,
) -> Result<(), Error> {
    match head_tree.get_path(prefix_path) {
        Ok(entry) if entry.filemode() == i32::from(FileMode::Commit) => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixIsSubmodule))
        }
        Ok(entry) if entry.filemode() == i32::from(FileMode::Tree) => Ok(()),
        Ok(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree)),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree))
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn require_prefix_not_submodule(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    head_tree: &Tree<'_>,
) -> Result<(), Error> {
    let Some(text) = gitmodules_text(operation, repo, head_tree)? else {
        return Ok(());
    };
    if prefix_is_registered_submodule(&text, prefix) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixIsSubmodule));
    }
    Ok(())
}

fn gitmodules_text(
    operation: &'static str,
    repo: &Repository,
    head_tree: &Tree<'_>,
) -> Result<Option<String>, Error> {
    let entry = match head_tree.get_path(Path::new(GITMODULES_FILE)) {
        Ok(entry) => entry,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(git_err(operation, err)),
    };
    let object = entry.to_object(repo).map_err(|err| git_err(operation, err))?;
    let Some(blob) = object.as_blob() else {
        return Ok(None);
    };
    Ok(std::str::from_utf8(blob.content()).ok().map(str::to_string))
}

fn prefix_is_registered_submodule(text: &str, prefix: &str) -> bool {
    text.lines().any(|line| match line.trim().split_once('=') {
        Some((key, value)) => key.trim() == GITMODULES_PATH_KEY && value.trim() == prefix,
        None => false,
    })
}

fn require_clean_at_prefix(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<(), Error> {
    let mut options = StatusOptions::new();
    options
        .pathspec(literal_pathspec_segment(prefix))
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut options)).map_err(|err| git_err(operation, err))?;
    if !statuses.is_empty() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::DirtyWorktree));
    }
    Ok(())
}

fn validated_remote_url(
    operation: &'static str,
    prefix: &str,
    remote_url: &str,
) -> Result<String, Error> {
    match sanitized_url(remote_url) {
        Ok(url) => Ok(url.display),
        Err(SubmoduleIssueReason::UrlUnsupportedForm) => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::UrlUnsupportedForm))
        }
        Err(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected)),
    }
}

fn validated_git_ref<'a>(
    operation: &'static str,
    prefix: &str,
    git_ref: &'a str,
) -> Result<&'a str, Error> {
    if git_ref.is_empty() || git_ref.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    Ok(git_ref)
}

fn fetch_anonymous<'repo>(
    operation: &'static str,
    repo: &'repo Repository,
    url: &str,
    git_ref: &str,
) -> Result<Commit<'repo>, Error> {
    let mut remote = repo.remote_anonymous(url).map_err(|err| git_err(operation, err))?;
    let deadline = Instant::now() + FETCH_TIME_BUDGET;
    let interrupted = Cell::new(false);
    let continue_transfer = || {
        let expired = Instant::now() >= deadline;
        if expired {
            interrupted.set(true);
        }
        !expired
    };
    {
        let mut callbacks = RemoteCallbacks::new();
        callbacks.transfer_progress(|_| continue_transfer());
        callbacks.sideband_progress(|_| continue_transfer());
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        remote.fetch(&[git_ref], Some(&mut options), NO_REFLOG_MESSAGE).map_err(|err| {
            if interrupted.get() {
                Error::Validation { reason: FETCH_TIMED_OUT_REASON.to_string() }
            } else {
                git_err(operation, err)
            }
        })?;
    }
    let fetch_head_oid =
        repo.refname_to_id(FETCH_HEAD_REF).map_err(|err| git_err(operation, err))?;
    repo.find_commit(fetch_head_oid).map_err(|err| git_err(operation, err))
}

fn grafted_tree(
    operation: &'static str,
    repo: &Repository,
    head_tree: &Tree<'_>,
    prefix_path: &Path,
    subtree_oid: Oid,
) -> Result<Oid, Error> {
    let mut updates = TreeUpdateBuilder::new();
    updates.upsert(prefix_path, subtree_oid, FileMode::Tree);
    updates.create_updated(repo, head_tree).map_err(|err| git_err(operation, err))
}

fn checkout_scoped(
    operation: &'static str,
    repo: &Repository,
    tree: &Tree<'_>,
    prefix: &str,
) -> Result<(), Error> {
    let literal_prefix = literal_pathspec_segment(prefix);
    let mut checkout = CheckoutBuilder::new();
    checkout.safe();
    checkout.path(literal_prefix.clone());
    checkout.path(format!("{literal_prefix}{CHILD_GLOB_SUFFIX}"));
    repo.checkout_tree(tree.as_object(), Some(&mut checkout)).map_err(|err| git_err(operation, err))
}

fn literal_pathspec_segment(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for (offset, character) in path.char_indices() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']') || (offset == 0 && character == ':') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn previous_subtree_entry(
    operation: &'static str,
    prefix: &str,
    repo_path: &str,
) -> Result<SubtreeEntry, Error> {
    let listing = crate::subtrees::list_subtrees(repo_path, || Ok(()))?;
    listing
        .entries
        .into_iter()
        .find(|entry| entry.prefix == prefix)
        .ok_or_else(|| refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree))
}

fn conflict_paths(operation: &'static str, index: &Index) -> Result<Vec<String>, Error> {
    let mut paths = BTreeSet::new();
    for conflict in index.conflicts().map_err(|err| git_err(operation, err))? {
        let conflict = conflict.map_err(|err| git_err(operation, err))?;
        for entry in [conflict.our, conflict.their, conflict.ancestor].into_iter().flatten() {
            let path = String::from_utf8(entry.path).map_err(|_| Error::Git {
                operation,
                detail: NON_UTF8_CONFLICT_PATH.to_string(),
            })?;
            paths.insert(path);
        }
    }
    Ok(paths.into_iter().collect())
}
