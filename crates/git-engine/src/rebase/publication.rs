use super::*;

use crate::external_filter::{filtered_statuses, with_clean_filters, worktree_differs};
use crate::notes_rewrite::{NotesRewrite, rewrite_notes};
use crate::programs::hooks::{HookCall, HookName, HookOutcome, run_hook};
use crate::status::SparsePatterns;
use crate::tree_switch::{
    SparseSplit, apply_sparse_entries, index_diff_paths, refuse_dirty_sparse_exclusions,
    sparse_split, tree_diff_paths,
};

const DETACHED_HEAD_DETAIL: &str = "rebasing detached HEAD is unsupported";
const DIRTY_SOURCE_DETAIL: &str = "the source index or worktree has local changes";
const OVERWRITE_DETAIL: &str = "untracked working tree files would be overwritten";
const SOURCE_INDEX_LOCK: &str = "index.lock";
const SOURCE_INDEX_LOCK_DETAIL: &str = "the source index is locked";
const REBASE_CHECKOUT_STEP: &str = "checkout";
const REBASE_RECOVERY_REFLOG: &str = "rebase (start): record recovery reference";
const INVALID_REFLOG_MESSAGE_DETAIL: &str = "rebase reflog message contains a NUL byte";
const RECOVERY_REF_SUFFIXES: [&str; 2] = [RECOVERY_OLD_SUFFIX, RECOVERY_NEW_SUFFIX];
const CONFLICT_PATH_DETAIL: &str = "cherry-pick conflict did not identify a path";
const DURABLE_OBJECT_DETAIL: &str = "the durable object database returned an unexpected object id";
const POST_REWRITE_ACTION: &str = "rebase";
const PRE_REBASE_REFUSED_DETAIL: &str = "configured pre-rebase hook refused";

pub(super) fn path_to_str(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, NON_UTF8_PATH_DETAIL))
}

pub(super) fn path_to_string(path: &Path) -> Result<String, Error> {
    Ok(path_to_str(path)?.to_string())
}

pub(super) fn rebase_step_index(value: usize) -> Result<u32, Error> {
    u32::try_from(value).map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

pub(super) fn conflict_paths(index: &git2::Index) -> Result<Vec<String>, Error> {
    let paths: Vec<_> = conflicted_index_paths(index, REBASE_CHERRY_PICK_STEP)
        .map_err(|error| match error {
            ConflictPathsError::Git { detail, .. } => rebase_error(REBASE_CHERRY_PICK_STEP, detail),
            ConflictPathsError::NonUtf8(error) => {
                rebase_error(REBASE_CHERRY_PICK_STEP, error.to_string())
            }
        })?
        .into_iter()
        .collect();
    if paths.is_empty() {
        return Err(rebase_error(REBASE_CHERRY_PICK_STEP, CONFLICT_PATH_DETAIL));
    }
    Ok(paths)
}

pub(super) fn source_branch(repository: &Repository) -> Result<String, Error> {
    let head = repository.head().map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if !head.is_branch() {
        return Err(rebase_error(REBASE_CAS_STEP, DETACHED_HEAD_DETAIL));
    }
    head.name().map(str::to_string).map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))
}

fn run_rebase_hook(
    repository: &Repository,
    name: HookName,
    argument: &str,
    input: Option<&[u8]>,
    environment: GitEnvironmentPolicy,
) -> Result<HookOutcome, Error> {
    let call = HookCall { name, arguments: vec![argument.into()], input, environment: Vec::new() };
    run_hook(repository, environment, call, None)
}

pub(super) fn run_pre_rebase_hook(
    repository: &Repository,
    upstream: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    match run_rebase_hook(repository, HookName::PreRebase, upstream, None, environment)? {
        HookOutcome::Refused(_) => {
            Err(rebase_error(REBASE_EXECUTE_STEP, PRE_REBASE_REFUSED_DETAIL))
        }
        HookOutcome::Absent | HookOutcome::Ignored(_) | HookOutcome::Passed(_) => Ok(()),
    }
}

pub(super) fn run_post_rewrite_hook(
    repository: &Repository,
    rewritten: &[(String, String)],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let commits = rewritten
        .iter()
        .map(|(old, new)| Ok((validated_oid(old)?, validated_oid(new)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    for warning in rewrite_notes(repository, environment, &NotesRewrite::Rebase, &commits) {
        eprintln!("{warning}");
    }
    let input: String = rewritten.iter().map(|(old, new)| format!("{old} {new}\n")).collect();
    run_rebase_hook(
        repository,
        HookName::PostRewrite,
        POST_REWRITE_ACTION,
        Some(input.as_bytes()),
        environment,
    )
    .map(drop)
}

pub(super) fn validate_source_tip(
    repository: &Repository,
    branch: &str,
    expected: Oid,
) -> Result<(), Error> {
    if source_branch(repository)? != branch
        || repository.refname_to_id(branch).map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?
            != expected
    {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL));
    }
    Ok(())
}

pub(crate) fn source_has_pending_changes(repository: &Repository) -> Result<bool, Error> {
    let mut options = git2::StatusOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    let statuses = filtered_statuses(repository, REBASE_CHECKOUT_STEP, &mut options)?;
    Ok(!statuses.is_empty())
}

fn dirty_source_detail(source: &Repository) -> Result<String, Error> {
    let paths = crate::status::dirty_workdir_paths(source, false, true)?
        .into_iter()
        .map(|path| String::from_utf8_lossy(&path).into_owned())
        .collect::<Vec<_>>();
    Ok(crate::sequence_state::recovery_paths_detail(DIRTY_SOURCE_DETAIL.to_owned(), &paths))
}

pub(super) fn require_clean_source(repository: &Repository) -> Result<(), Error> {
    if source_has_pending_changes(repository)? || repository_operation_in_progress(repository)? {
        return Err(rebase_error(REBASE_CHECKOUT_STEP, dirty_source_detail(repository)?));
    }
    Ok(())
}

fn checkout_matches(repository: &Repository, tree: &git2::Tree<'_>) -> Result<bool, Error> {
    let mut options = git2::DiffOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    let index_diff = repository
        .diff_tree_to_index(Some(tree), None, None)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let edited = worktree_differs(
        repository,
        GitEnvironmentPolicy::ScrubInherited,
        REBASE_CHECKOUT_STEP,
        None,
        &mut options,
    )?;
    Ok(index_diff.deltas().len() == 0 && !edited)
}

pub(super) fn sequencer_recovery_ref(directory: &Path, suffix: &str) -> Result<String, Error> {
    let name =
        directory.file_name().and_then(|name| name.to_str()).ok_or_else(invalid_sequencer_path)?;
    Ok(format!("{RECOVERY_REF_PREFIX}/{name}/{suffix}"))
}

pub(super) fn remove_recovery_refs(
    source: &Repository,
    sequencer: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    for suffix in RECOVERY_REF_SUFFIXES {
        let name = sequencer_recovery_ref(sequencer, suffix)?;
        match source.find_reference(&name) {
            Ok(reference) => {
                crate::ref_transaction::delete_reference(source, &reference, environment)?
            }
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(rebase_git_error(REBASE_EXECUTE_STEP, error)),
        }
    }
    Ok(())
}

pub(super) fn persist_rebase_result(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), SessionFailure> {
    let expected = validated_oid(&session.plan.head_oid)?;
    if source_branch(source_repository)? != session.source_branch {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL).into());
    }
    let mut transaction = transaction(source_repository, environment, REBASE_CAS_STEP)?;
    transaction.lock_ref(DETACHED_HEAD_REF)?;
    transaction.lock_ref(&session.source_branch)?;
    if source_branch(source_repository)? != session.source_branch {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL).into());
    }
    let result_ref = recovery_ref(sequencer_repository, RECOVERY_NEW_SUFFIX)?;
    let original_ref = recovery_ref(sequencer_repository, RECOVERY_OLD_SUFFIX)?;
    let recovering = match source_repository.find_reference(&result_ref) {
        Ok(reference) => {
            if reference.target() != Some(head)
                || source_repository
                    .refname_to_id(&original_ref)
                    .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?
                    != expected
            {
                return Err(rebase_error(REBASE_CAS_STEP, SESSION_MISMATCH_DETAIL).into());
            }
            true
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => return Err(rebase_git_error(REBASE_CAS_STEP, error).into()),
    };
    let already_checked_out = if recovering {
        let tree = source_repository
            .find_commit(head)
            .and_then(|commit| commit.tree())
            .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
        checkout_matches(source_repository, &tree)?
    } else {
        false
    };
    let actual = source_repository
        .refname_to_id(&session.source_branch)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if recovering && actual == head && already_checked_out {
        return require_clean_source(source_repository).map_err(Into::into);
    }
    validate_source_tip(source_repository, &session.source_branch, expected)?;
    if !already_checked_out {
        require_clean_source(source_repository)?;
    }
    let source_objects =
        source_repository.odb().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    let sequencer_objects =
        sequencer_repository.odb().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    persist_commit(&source_objects, &sequencer_objects, sequencer_repository, head)?;
    let result_commit = source_repository
        .find_commit(head)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let result_tree =
        result_commit.tree().map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let reflog_message = session.effective_reflog_message();
    std::ffi::CString::new(reflog_message)
        .map_err(|_| rebase_error(REBASE_CAS_STEP, INVALID_REFLOG_MESSAGE_DETAIL))?;
    transaction.set_target(
        &session.source_branch,
        head,
        Some(&result_commit.committer()),
        reflog_message,
    )?;
    let transaction = match transaction.prepare() {
        Ok(transaction) => transaction,
        Err(error) if already_checked_out => return Err(error.into()),
        Err(error) => {
            return rollback_checkout_failure(
                source_repository,
                sequencer_repository,
                session,
                error,
                environment,
            );
        }
    };
    let checked_out = (|| {
        for (name, oid) in [(&original_ref, expected), (&result_ref, head)] {
            source_repository
                .reference(name, oid, true, REBASE_RECOVERY_REFLOG)
                .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
        }
        if !already_checked_out {
            require_unlocked_index(source_repository)?;
            checkout_rebase_tree(
                source_repository,
                &result_tree,
                None,
                session.publication_only,
                false,
            )?;
        }
        if checkout_matches(source_repository, &result_tree)? {
            Ok(())
        } else {
            Err(rebase_error(REBASE_CHECKOUT_STEP, dirty_source_detail(source_repository)?))
        }
    })();
    if let Err(error) = checked_out {
        return rollback_checkout_failure(
            source_repository,
            sequencer_repository,
            session,
            transaction.abort(error),
            environment,
        );
    }
    transaction.finish()?;
    validate_source_tip(source_repository, &session.source_branch, head)?;
    require_clean_source(source_repository).map_err(Into::into)
}

fn require_unlocked_index(source: &Repository) -> Result<(), Error> {
    if path_is_missing(&source.path().join(SOURCE_INDEX_LOCK))? {
        Ok(())
    } else {
        Err(rebase_error(REBASE_CHECKOUT_STEP, SOURCE_INDEX_LOCK_DETAIL))
    }
}

pub(super) fn restore_original_checkout(
    source: &Repository,
    session: &RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let original = validated_oid(&session.plan.head_oid)?;
    let mut transaction =
        transaction(source, GitEnvironmentPolicy::ScrubInherited, REBASE_CAS_STEP)?;
    transaction.lock_ref(DETACHED_HEAD_REF)?;
    transaction.lock_ref(&session.source_branch)?;
    validate_source_tip(source, &session.source_branch, original)?;
    let tree = |oid| {
        source
            .find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| rebase_git_error(REBASE_CHECKOUT_STEP, error))
    };
    let original = tree(original)?;
    if checkout_matches(source, &original)? {
        return Ok(());
    }
    require_unlocked_index(source)?;
    let head = tree(head)?;
    require_no_staged_changes(source, &head, &original)?;
    checkout_rebase_tree(source, &original, Some(&head), true, false)
}

fn require_no_staged_changes(
    source: &Repository,
    head: &git2::Tree<'_>,
    original: &git2::Tree<'_>,
) -> Result<(), Error> {
    let failed = |error| rebase_git_error(REBASE_CHECKOUT_STEP, error);
    let mut options = git2::DiffOptions::new();
    options.include_typechange(true);
    let diff =
        source.diff_tree_to_tree(Some(head), Some(original), Some(&mut options)).map_err(failed)?;
    let index = source.index().map_err(failed)?;
    let mut blockers =
        crate::sequence_state::recovery_conflict_paths(REBASE_CHECKOUT_STEP, &index)?
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
    for delta in diff.deltas() {
        let files = [delta.old_file(), delta.new_file()];
        let path = files[1]
            .path()
            .ok_or_else(|| rebase_error(REBASE_CHECKOUT_STEP, DIRTY_SOURCE_DETAIL))?;
        let staged = index.get_path(path, 0).map(|entry| (entry.id, entry.mode));
        if !files
            .iter()
            .any(|file| staged == file.exists().then(|| (file.id(), u32::from(file.mode()))))
        {
            blockers.insert(path.to_string_lossy().into_owned());
        }
    }
    if blockers.is_empty() {
        Ok(())
    } else {
        Err(rebase_error(
            REBASE_CHECKOUT_STEP,
            crate::sequence_state::recovery_paths_detail(
                DIRTY_SOURCE_DETAIL.to_owned(),
                &blockers.into_iter().collect::<Vec<_>>(),
            ),
        ))
    }
}

fn rollback_checkout_failure(
    source: &Repository,
    sequencer: &Repository,
    session: &mut RebaseSession,
    error: Error,
    environment: GitEnvironmentPolicy,
) -> Result<(), SessionFailure> {
    let cleanup = (|| {
        let path = sequencer.workdir().ok_or_else(invalid_sequencer_path)?;
        session.phase = SessionPhase::Replay;
        write_rebase_session(sequencer, session)?;
        remove_recovery_refs(source, path, environment)
    })();
    Err(match cleanup {
        Ok(()) => SessionFailure::SafeRefusal(error),
        Err(cleanup) => {
            SessionFailure::Retained(crate::worktrees::with_rollback(error, Err(cleanup)))
        }
    })
}

pub(super) fn preflight_rebase_checkout(
    source: &Repository,
    sequencer: &Repository,
    session: &RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let mut present = 0;
    for suffix in RECOVERY_REF_SUFFIXES {
        let reference = recovery_ref(sequencer, suffix)?;
        match source.find_reference(&reference) {
            Ok(_) => present += 1,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(rebase_git_error(REBASE_CHECKOUT_STEP, error)),
        }
    }
    if present == RECOVERY_REF_SUFFIXES.len() {
        return Ok(());
    }
    let source_objects =
        source.odb().map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    let sequencer_objects =
        sequencer.odb().map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    persist_commit(&source_objects, &sequencer_objects, sequencer, head)?;
    let tree = source
        .find_commit(head)
        .and_then(|commit| commit.tree())
        .map_err(|error| rebase_git_error(REBASE_CHECKOUT_STEP, error))?;
    checkout_rebase_tree(source, &tree, None, session.publication_only, true)
}

// Restricted to the sparse cone, or a sparse checkout gains every path
// of the target tree. See NGG-4426.
fn checkout_rebase_tree(
    source: &Repository,
    tree: &git2::Tree<'_>,
    baseline: Option<&git2::Tree<'_>>,
    publication_only: bool,
    dry_run: bool,
) -> Result<(), Error> {
    let mut conflicting_paths = Vec::new();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout
        .safe()
        .notify_on(git2::CheckoutNotificationType::CONFLICT)
        .disable_pathspec_match(true);
    if let Some(baseline) = baseline {
        checkout.baseline(baseline);
    }
    if publication_only {
        checkout.overwrite_ignored(false);
    }
    if dry_run {
        checkout.dry_run().update_index(false);
    }
    checkout.notify(|_, path, _, _, _| {
        if let Some(path) = path {
            conflicting_paths.push(path.to_path_buf());
        }
        true
    });
    let cone = sparse_cone(source, tree, baseline)?;
    if let Some((included, _)) = &cone {
        for path in included {
            checkout
                .path(path.as_slice())
                .map_err(|error| rebase_git_error(REBASE_CHECKOUT_STEP, error))?;
        }
    }
    let nothing_inside = cone.as_ref().is_some_and(|(included, _)| included.is_empty());
    let session_result: Result<Result<(), git2::Error>, Error> = if nothing_inside {
        Ok(Ok(()))
    } else {
        with_clean_filters(source, GitEnvironmentPolicy::ScrubInherited, || {
            let repo =
                require_unfiltered_checkout(source, Some(tree.as_object()), None, &checkout)?;
            Ok(repo.checkout_tree(tree.as_object(), Some(&mut checkout)))
        })
    };
    let result = session_result?;
    drop(checkout);
    result.map_err(|error| {
        if conflicting_paths.is_empty() {
            rebase_git_error(REBASE_CHECKOUT_STEP, error)
        } else {
            checkout_collision_error(
                REBASE_CHECKOUT_STEP,
                format!("{OVERWRITE_DETAIL}: {conflicting_paths:?}"),
            )
        }
    })?;
    match cone {
        Some((_, excluded)) if !dry_run => apply_sparse_entries(source, &excluded).map(drop),
        _ => Ok(()),
    }
}

fn sparse_cone(
    source: &Repository,
    tree: &git2::Tree<'_>,
    baseline: Option<&git2::Tree<'_>>,
) -> Result<Option<SparseSplit>, Error> {
    let index = source.index().map_err(|error| rebase_git_error(REBASE_CHECKOUT_STEP, error))?;
    let sparse = SparsePatterns::read(source, &index)?;
    if !sparse.restricts_worktree() {
        return Ok(None);
    }
    let touched = match baseline {
        Some(baseline) => tree_diff_paths(source, Some(baseline), tree)?,
        None => index_diff_paths(source, tree, &index)?,
    };
    refuse_dirty_sparse_exclusions(
        source,
        GitEnvironmentPolicy::ScrubInherited,
        &sparse,
        &touched,
    )?;
    sparse_split(&sparse, tree, &touched, &std::collections::BTreeSet::new()).map(Some)
}

fn persist_commit(
    source_objects: &git2::Odb,
    sequencer_objects: &git2::Odb,
    sequencer_repository: &Repository,
    oid: Oid,
) -> Result<(), Error> {
    if source_objects.exists(oid) {
        return Ok(());
    }
    let commit = sequencer_repository
        .find_commit(oid)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    persist_tree(source_objects, sequencer_objects, sequencer_repository, commit.tree_id())?;
    for parent_oid in commit.parent_ids() {
        persist_commit(source_objects, sequencer_objects, sequencer_repository, parent_oid)?;
    }
    persist_object(source_objects, sequencer_objects, oid)
}

fn persist_tree(
    source_objects: &git2::Odb,
    sequencer_objects: &git2::Odb,
    sequencer_repository: &Repository,
    oid: Oid,
) -> Result<(), Error> {
    if source_objects.exists(oid) {
        return Ok(());
    }
    let tree = sequencer_repository
        .find_tree(oid)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    for entry in &tree {
        match entry.kind() {
            Some(git2::ObjectType::Tree) => {
                persist_tree(source_objects, sequencer_objects, sequencer_repository, entry.id())?;
            }
            Some(git2::ObjectType::Blob) => {
                persist_object(source_objects, sequencer_objects, entry.id())?;
            }
            _ => {}
        }
    }
    persist_object(source_objects, sequencer_objects, oid)
}

fn persist_object(
    source_objects: &git2::Odb,
    sequencer_objects: &git2::Odb,
    oid: Oid,
) -> Result<(), Error> {
    if source_objects.exists(oid) {
        return Ok(());
    }
    let object =
        sequencer_objects.read(oid).map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    let written_oid = source_objects
        .write(object.kind(), object.data())
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    if written_oid != oid {
        return Err(rebase_error(REBASE_EXECUTE_STEP, DURABLE_OBJECT_DETAIL));
    }
    Ok(())
}
