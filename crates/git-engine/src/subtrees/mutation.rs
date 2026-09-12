use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use git2::build::{CheckoutBuilder, TreeUpdateBuilder};
use git2::{
    Commit, ErrorCode, FetchOptions, FileMode, Index, MergeOptions, Oid, Reference,
    RemoteCallbacks, RemoteRedirect, Repository, StatusOptions, Tree,
};
use shared_errors::{Error, SubtreeMutationRefusal};
use shared_types::{SubmoduleIssueReason, SubmoduleUrlScheme, SubtreeEntry};

use crate::repository::{git_err, open_repository};
use crate::submodules::gitmodules::sanitized_url;

const ADD_OPERATION: &str = "add_subtree";
const PULL_OPERATION: &str = "pull_subtree";
const HEAD_REF: &str = "HEAD";
// see NGG-193: a private scratch ref, never FETCH_HEAD, so a concurrent
// fetch elsewhere in the repo cannot race this operation's read of it.
const SUBTREE_FETCH_REF: &str = "refs/gitvane/subtree-fetch";
const CHILD_GLOB_SUFFIX: &str = "/**";
const FETCH_TIME_BUDGET: Duration = Duration::from_secs(60);
const FETCH_TIMED_OUT_REASON: &str = "subtree fetch exceeded its time budget";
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
const GITMODULES_FILE: &str = ".gitmodules";
const GITMODULES_PATH_KEY: &str = "path";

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
    require_prefix_not_submodule(ADD_OPERATION, prefix, &repo, &head_tree)?;
    require_clean_at_prefix(ADD_OPERATION, prefix, &repo)?;
    let url = validated_remote_url(ADD_OPERATION, prefix, remote_url)?;
    let git_ref = validated_git_ref(ADD_OPERATION, prefix, git_ref)?;
    let fetched = fetch_anonymous(ADD_OPERATION, &repo, &url.fetch_url, &git_ref)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(ADD_OPERATION, err))?;

    let new_tree_oid =
        grafted_tree(ADD_OPERATION, &repo, &head_tree, &prefix_path, fetched_tree.id())?;
    let new_tree = repo.find_tree(new_tree_oid).map_err(|err| git_err(ADD_OPERATION, err))?;

    let signature = repo
        .signature()
        .map_err(|_| refused(ADD_OPERATION, prefix, SubtreeMutationRefusal::MissingIdentity))?;
    let mainline_oid = if squash { None } else { Some(head.id()) };
    let message = subtree_message(
        ADD_SUBJECT_PREFIX,
        prefix,
        fetched.id(),
        mainline_oid,
        url.trailer_hint.as_deref(),
    );
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    // see NGG-193: checkout before commit; HEAD must stay at the
    // pre-mutation tree while checking out, or libgit2 treats the
    // untouched worktree as conflicting with the new baseline.
    if let Err(err) = checkout_scoped(ADD_OPERATION, &repo, &new_tree, prefix) {
        let _ = rollback_prefix(ADD_OPERATION, &repo, &head, &head_tree, prefix);
        return Err(err);
    }
    let commit_oid =
        match repo.commit(Some(HEAD_REF), &signature, &signature, &message, &new_tree, &parents) {
            Ok(oid) => oid,
            Err(err) => {
                let _ = rollback_prefix(ADD_OPERATION, &repo, &head, &head_tree, prefix);
                return Err(git_err(ADD_OPERATION, err));
            }
        };

    Ok(SubtreeEntry {
        prefix: prefix.to_string(),
        split_commit: Some(fetched.id().to_string()),
        mainline_commit: mainline_oid.map(|oid| oid.to_string()),
        remote_hint: url.trailer_hint,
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
    let fetched = fetch_anonymous(PULL_OPERATION, &repo, &url.fetch_url, &git_ref)?;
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
    let message = subtree_message(
        PULL_SUBJECT_PREFIX,
        prefix,
        fetched.id(),
        mainline_oid,
        url.trailer_hint.as_deref(),
    );
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    // see NGG-193: checkout before commit, same reasoning as add_subtree.
    if let Err(err) = checkout_scoped(PULL_OPERATION, &repo, &merged_tree, prefix) {
        let _ = rollback_prefix(PULL_OPERATION, &repo, &head, &head_tree, prefix);
        return Err(err);
    }
    let commit_oid =
        match repo.commit(Some(HEAD_REF), &signature, &signature, &message, &merged_tree, &parents)
        {
            Ok(oid) => oid,
            Err(err) => {
                let _ = rollback_prefix(PULL_OPERATION, &repo, &head, &head_tree, prefix);
                return Err(git_err(PULL_OPERATION, err));
            }
        };

    Ok(SubtreeEntry {
        prefix: prefix.to_string(),
        split_commit: Some(fetched.id().to_string()),
        mainline_commit: mainline_oid.map(|oid| oid.to_string()),
        remote_hint: url.trailer_hint,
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
    remote_hint: Option<&str>,
) -> String {
    let mut message = format!("{subject} '{prefix}/' from commit '{fetched_oid}'\n\n");
    message.push_str(&format!("{DIR_TRAILER_PREFIX} {prefix}\n"));
    if let Some(mainline_oid) = mainline_oid {
        message.push_str(&format!("{MAINLINE_TRAILER_PREFIX} {mainline_oid}\n"));
    }
    message.push_str(&format!("{SPLIT_TRAILER_PREFIX} {fetched_oid}\n"));
    if let Some(remote_hint) = remote_hint {
        message.push_str(&format!("{REMOTE_TRAILER_PREFIX} {remote_hint}\n"));
    }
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
    let literal_prefix = literal_pathspec_segment(prefix);
    let mut options = StatusOptions::new();
    options
        .pathspec(literal_prefix.clone())
        .pathspec(format!("{literal_prefix}{CHILD_GLOB_SUFFIX}"))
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

struct RemoteUrl {
    fetch_url: String,
    trailer_hint: Option<String>,
}

fn validated_remote_url(
    operation: &'static str,
    prefix: &str,
    remote_url: &str,
) -> Result<RemoteUrl, Error> {
    match sanitized_url(remote_url) {
        Ok(url) => {
            let trailer_hint = match url.scheme {
                SubmoduleUrlScheme::File | SubmoduleUrlScheme::Relative => None,
                _ => Some(url.display.clone()),
            };
            Ok(RemoteUrl { fetch_url: url.display, trailer_hint })
        }
        Err(SubmoduleIssueReason::UrlUnsupportedForm) => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::UrlUnsupportedForm))
        }
        Err(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected)),
    }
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
) -> Result<String, Error> {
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
        return Ok(HEAD_REF.to_string());
    }
    if is_hex_object_id(git_ref) {
        return Ok(git_ref.to_string());
    }
    if git_ref.starts_with(REFS_PREFIX) {
        if !Reference::is_valid_name(git_ref) {
            return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
        }
        return Ok(git_ref.to_string());
    }
    let qualified_for_validation = format!("{BRANCH_REF_PREFIX}{git_ref}");
    if !Reference::is_valid_name(&qualified_for_validation) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    Ok(git_ref.to_string())
}

fn fetch_anonymous<'repo>(
    operation: &'static str,
    repo: &'repo Repository,
    url: &str,
    git_ref: &str,
) -> Result<Commit<'repo>, Error> {
    let fetched_oid = perform_fetch(operation, repo, url, git_ref)?;
    repo.find_commit(fetched_oid).map_err(|err| git_err(operation, err))
}

fn perform_fetch(
    operation: &'static str,
    repo: &Repository,
    url: &str,
    git_ref: &str,
) -> Result<Oid, Error> {
    let mut remote = repo.remote_anonymous(url).map_err(|err| git_err(operation, err))?;
    let mut options = FetchOptions::new();
    options.follow_redirects(RemoteRedirect::None);
    let deadline = Instant::now() + FETCH_TIME_BUDGET;
    let timed_out = Rc::new(Cell::new(false));
    let timed_out_writer = Rc::clone(&timed_out);
    let mut callbacks = RemoteCallbacks::new();
    callbacks.transfer_progress(move |_progress| {
        if Instant::now() >= deadline {
            timed_out_writer.set(true);
            false
        } else {
            true
        }
    });
    options.remote_callbacks(callbacks);
    let refspec = format!("{git_ref}:{SUBTREE_FETCH_REF}");
    let fetch_outcome = remote.fetch(&[refspec.as_str()], Some(&mut options), NO_REFLOG_MESSAGE);
    if let Err(err) = fetch_outcome {
        delete_subtree_fetch_ref(repo);
        return Err(if timed_out.get() {
            Error::Validation { reason: FETCH_TIMED_OUT_REASON.to_string() }
        } else {
            git_err(operation, err)
        });
    }
    let result = match repo.refname_to_id(SUBTREE_FETCH_REF) {
        Ok(oid) => Ok(oid),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(Error::GitRefNotFound { operation, git_ref: git_ref.to_string() })
        }
        Err(err) => Err(git_err(operation, err)),
    };
    delete_subtree_fetch_ref(repo);
    result
}

fn delete_subtree_fetch_ref(repo: &Repository) {
    if let Ok(mut reference) = repo.find_reference(SUBTREE_FETCH_REF) {
        let _ = reference.delete();
    }
}

fn rollback_prefix(
    operation: &'static str,
    repo: &Repository,
    head: &Commit<'_>,
    head_tree: &Tree<'_>,
    prefix: &str,
) -> Result<(), Error> {
    let literal_prefix = literal_pathspec_segment(prefix);
    let child_glob = format!("{literal_prefix}{CHILD_GLOB_SUFFIX}");
    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    checkout.remove_untracked(true);
    checkout.path(literal_prefix.clone());
    checkout.path(child_glob.clone());
    repo.checkout_tree(head_tree.as_object(), Some(&mut checkout))
        .map_err(|err| git_err(operation, err))?;
    repo.reset_default(Some(head.as_object()), [literal_prefix, child_glob])
        .map_err(|err| git_err(operation, err))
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
