use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use git2::build::{CheckoutBuilder, TreeUpdateBuilder};
use git2::{
    Commit, ErrorCode, FetchOptions, FileMode, Index, MergeOptions, Oid, Reference, RemoteRedirect,
    Repository, StatusOptions, Tree,
};
use shared_errors::{Error, SubtreeMutationRefusal};
use shared_types::{SubmoduleIssueReason, SubtreeEntry};

use crate::repository::{git_err, open_repository};
use crate::submodules::gitmodules::sanitized_url;

const ADD_OPERATION: &str = "add_subtree";
const PULL_OPERATION: &str = "pull_subtree";
const HEAD_REF: &str = "HEAD";
const FETCH_HEAD_REF: &str = "FETCH_HEAD";
const CHILD_GLOB_SUFFIX: &str = "/**";
const FETCH_TIME_BUDGET: Duration = Duration::from_secs(60);
const FETCH_TIMED_OUT_REASON: &str = "subtree fetch exceeded its time budget";
const FETCH_THREAD_DISCONNECTED: &str = "subtree fetch worker thread disconnected unexpectedly";
const NON_UTF8_CONFLICT_PATH: &str = "conflicted path is not UTF-8";
const NO_REFLOG_MESSAGE: Option<&str> = None;
const DIR_TRAILER_PREFIX: &str = "git-subtree-dir:";
const SPLIT_TRAILER_PREFIX: &str = "git-subtree-split:";
const MAINLINE_TRAILER_PREFIX: &str = "git-subtree-mainline:";
// see NGG-193: GitVane extension trailer, not part of upstream git-subtree.
const REMOTE_TRAILER_PREFIX: &str = "git-subtree-remote:";
const PATH_SEPARATOR: char = '/';
const PATHSPEC_NEGATION: char = '!';
const MAX_OBJECT_ID_HEX_LEN: usize = 40;
const REF_UNSAFE_CHARS: [char; 6] = [':', '*', '?', '^', '~', '['];
const REFS_PREFIX: &str = "refs/";
const BRANCH_REF_PREFIX: &str = "refs/heads/";
const ROLLBACK_REFLOG_MESSAGE: &str = "rollback: subtree mutation checkout failed";
const HEAD_NAME_NOT_UTF8: &str = "HEAD reference name is not valid UTF-8";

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
    let prefix_path = validated_prefix(ADD_OPERATION, prefix, &repo)?;
    require_prefix_absent(ADD_OPERATION, prefix, &head_tree, &prefix_path)?;
    require_clean_at_prefix(ADD_OPERATION, prefix, &repo)?;
    let url = validated_remote_url(ADD_OPERATION, prefix, remote_url)?;
    let git_ref = validated_git_ref(ADD_OPERATION, prefix, git_ref)?;
    let fetched = fetch_anonymous(ADD_OPERATION, repo_path, &repo, &url, git_ref)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(ADD_OPERATION, err))?;

    let new_tree_oid =
        grafted_tree(ADD_OPERATION, &repo, &head_tree, &prefix_path, fetched_tree.id())?;
    let new_tree = repo.find_tree(new_tree_oid).map_err(|err| git_err(ADD_OPERATION, err))?;

    let signature = repo
        .signature()
        .map_err(|_| refused(ADD_OPERATION, prefix, SubtreeMutationRefusal::MissingIdentity))?;
    let mainline_oid = if squash { None } else { Some(head.id()) };
    let message = subtree_message(ADD_SUBJECT_PREFIX, prefix, fetched.id(), mainline_oid, &url);
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    let head_ref_name = current_head_ref_name(ADD_OPERATION, &repo)?;
    let previous_head_oid = head.id();
    let commit_oid = repo
        .commit(Some(HEAD_REF), &signature, &signature, &message, &new_tree, &parents)
        .map_err(|err| git_err(ADD_OPERATION, err))?;
    if let Err(checkout_err) = checkout_scoped(ADD_OPERATION, &repo, &new_tree, prefix) {
        rollback_head(ADD_OPERATION, &repo, &head_ref_name, previous_head_oid)?;
        return Err(checkout_err);
    }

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
    let prefix_path = validated_prefix(PULL_OPERATION, prefix, &repo)?;
    require_prefix_present(PULL_OPERATION, prefix, &head_tree, &prefix_path)?;
    require_clean_at_prefix(PULL_OPERATION, prefix, &repo)?;
    let previous = previous_subtree_entry(PULL_OPERATION, prefix, repo_path)?;
    let previous_split = previous
        .split_commit
        .ok_or_else(|| refused(PULL_OPERATION, prefix, SubtreeMutationRefusal::NoPriorSubtree))?;
    let previous_split_oid =
        Oid::from_str(&previous_split).map_err(|err| git_err(PULL_OPERATION, err))?;

    let url = validated_remote_url(PULL_OPERATION, prefix, remote_url)?;
    let git_ref = validated_git_ref(PULL_OPERATION, prefix, git_ref)?;
    let fetched = fetch_anonymous(PULL_OPERATION, repo_path, &repo, &url, git_ref)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(PULL_OPERATION, err))?;
    let previous_split_tree =
        resolve_previous_split_tree(PULL_OPERATION, prefix, &repo, previous_split_oid)?;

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
    let message = subtree_message(PULL_SUBJECT_PREFIX, prefix, fetched.id(), mainline_oid, &url);
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    let head_ref_name = current_head_ref_name(PULL_OPERATION, &repo)?;
    let previous_head_oid = head.id();
    let commit_oid = repo
        .commit(Some(HEAD_REF), &signature, &signature, &message, &merged_tree, &parents)
        .map_err(|err| git_err(PULL_OPERATION, err))?;
    if let Err(checkout_err) = checkout_scoped(PULL_OPERATION, &repo, &merged_tree, prefix) {
        rollback_head(PULL_OPERATION, &repo, &head_ref_name, previous_head_oid)?;
        return Err(checkout_err);
    }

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
    remote_url: &str,
) -> String {
    let mut message = format!("{subject} '{prefix}/' from commit '{fetched_oid}'\n\n");
    message.push_str(&format!("{DIR_TRAILER_PREFIX} {prefix}\n"));
    if let Some(mainline_oid) = mainline_oid {
        message.push_str(&format!("{MAINLINE_TRAILER_PREFIX} {mainline_oid}\n"));
    }
    message.push_str(&format!("{SPLIT_TRAILER_PREFIX} {fetched_oid}\n"));
    message.push_str(&format!("{REMOTE_TRAILER_PREFIX} {remote_url}\n"));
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

fn validated_prefix(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<PathBuf, Error> {
    if prefix.is_empty() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixEscapesRoot));
    }
    if prefix.ends_with(PATH_SEPARATOR) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixTrailingSlash));
    }
    if prefix.contains('\\') {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixContainsBackslash));
    }
    if prefix.starts_with(PATHSPEC_NEGATION) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixNegatesPathspec));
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
    require_no_symlink_components(operation, prefix, repo, candidate)?;
    Ok(candidate.to_path_buf())
}

fn require_no_symlink_components(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    prefix_path: &Path,
) -> Result<(), Error> {
    let workdir = repo.workdir().ok_or_else(|| {
        refused(operation, prefix, SubtreeMutationRefusal::WorkingTreeUnavailable)
    })?;
    let mut walked = workdir.to_path_buf();
    for component in prefix_path.components() {
        walked.push(component);
        match std::fs::symlink_metadata(&walked) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(refused(
                    operation,
                    prefix,
                    SubtreeMutationRefusal::PrefixComponentIsSymlink,
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(Error::Git { operation, detail: err.to_string() }),
        }
    }
    Ok(())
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

fn require_clean_at_prefix(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<(), Error> {
    let mut index = repo.index().map_err(|err| git_err(operation, err))?;
    index.read(true).map_err(|err| git_err(operation, err))?;
    let literal_prefix = literal_pathspec_segment(prefix);
    let mut options = StatusOptions::new();
    options
        .pathspec(literal_prefix.clone())
        .pathspec(format!("{literal_prefix}{CHILD_GLOB_SUFFIX}"))
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .exclude_submodules(true)
        .update_index(true);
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

enum ResolvedGitRef {
    RefName(String),
}

fn is_hex_object_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OBJECT_ID_HEX_LEN
        && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn validated_git_ref(
    operation: &'static str,
    prefix: &str,
    git_ref: &str,
) -> Result<ResolvedGitRef, Error> {
    if git_ref.is_empty() || git_ref.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    if git_ref.starts_with('+')
        || git_ref.starts_with('-')
        || git_ref.chars().any(|ch| REF_UNSAFE_CHARS.contains(&ch))
    {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    if git_ref == HEAD_REF {
        return Ok(ResolvedGitRef::RefName(HEAD_REF.to_string()));
    }
    if is_hex_object_id(git_ref) {
        return Ok(ResolvedGitRef::RefName(git_ref.to_string()));
    }
    if git_ref.starts_with(REFS_PREFIX) {
        if !Reference::is_valid_name(git_ref) {
            return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
        }
        return Ok(ResolvedGitRef::RefName(git_ref.to_string()));
    }
    let qualified = format!("{BRANCH_REF_PREFIX}{git_ref}");
    if !Reference::is_valid_name(&qualified) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    Ok(ResolvedGitRef::RefName(qualified))
}

fn fetch_anonymous<'repo>(
    operation: &'static str,
    repo_path: &str,
    repo: &'repo Repository,
    url: &str,
    git_ref: ResolvedGitRef,
) -> Result<Commit<'repo>, Error> {
    let ResolvedGitRef::RefName(refspec) = git_ref;
    let owned_repo_path = repo_path.to_string();
    let owned_url = url.to_string();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let outcome = perform_fetch(operation, &owned_repo_path, &owned_url, &refspec);
        let _ = sender.send(outcome);
    });
    let fetch_head_oid = match receiver.recv_timeout(FETCH_TIME_BUDGET) {
        Ok(Ok(oid)) => oid,
        Ok(Err(error)) => return Err(error),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            return Err(Error::Validation { reason: FETCH_TIMED_OUT_REASON.to_string() });
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            return Err(Error::Git { operation, detail: FETCH_THREAD_DISCONNECTED.to_string() });
        }
    };
    repo.find_commit(fetch_head_oid).map_err(|err| git_err(operation, err))
}

fn perform_fetch(
    operation: &'static str,
    repo_path: &str,
    url: &str,
    refspec: &str,
) -> Result<Oid, Error> {
    let repo = open_repository(repo_path)?;
    let mut remote = repo.remote_anonymous(url).map_err(|err| git_err(operation, err))?;
    let mut options = FetchOptions::new();
    options.follow_redirects(RemoteRedirect::None);
    remote
        .fetch(&[refspec], Some(&mut options), NO_REFLOG_MESSAGE)
        .map_err(|err| git_err(operation, err))?;
    repo.refname_to_id(FETCH_HEAD_REF).map_err(|err| git_err(operation, err))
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
        if matches!(character, '\\' | '*' | '?' | '[' | ']' | '!')
            || (offset == 0 && character == ':')
        {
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

fn resolve_previous_split_tree<'repo>(
    operation: &'static str,
    prefix: &str,
    repo: &'repo Repository,
    previous_split_oid: Oid,
) -> Result<Tree<'repo>, Error> {
    match repo.find_commit(previous_split_oid) {
        Ok(commit) => commit.tree().map_err(|err| git_err(operation, err)),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::SplitCommitMissing))
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn current_head_ref_name(operation: &'static str, repo: &Repository) -> Result<String, Error> {
    let head = repo.head().map_err(|err| git_err(operation, err))?;
    head.name()
        .map(str::to_string)
        .map_err(|_| Error::Git { operation, detail: HEAD_NAME_NOT_UTF8.to_string() })
}

fn rollback_head(
    operation: &'static str,
    repo: &Repository,
    head_ref_name: &str,
    previous_oid: Oid,
) -> Result<(), Error> {
    repo.reference(head_ref_name, previous_oid, true, ROLLBACK_REFLOG_MESSAGE)
        .map(|_| ())
        .map_err(|err| git_err(operation, err))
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
