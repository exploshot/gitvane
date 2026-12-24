use super::*;

pub(super) fn operation_holds_branch(
    repo: &mut Repository,
    candidate: &MergeCleanupCandidate,
) -> Result<bool, Error> {
    match repo.state() {
        RepositoryState::Merge => {
            let mut merge_heads = Vec::new();
            repo.mergehead_foreach(|oid| {
                merge_heads.push(*oid);
                true
            })
            .map_err(|error| git_err(OPERATION, error))?;
            let tip = crate::validation::parse_repository_oid(repo, &candidate.tip_oid)
                .map_err(|error| git_err(OPERATION, error))?;
            Ok(merge_heads.contains(&tip)
                || operation_claims_branch(repo.path(), &candidate.branch_name)?)
        }
        _ => operation_claims_branch(repo.path(), &candidate.branch_name),
    }
}

pub(crate) fn operation_claims_branch(admin: &Path, branch_name: &str) -> Result<bool, Error> {
    match std::fs::symlink_metadata(admin) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(operation_file_error(error)),
    }
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    for (path, expected) in REBASE_BRANCH_FILES
        .iter()
        .map(|path| (*path, branch_ref.as_bytes()))
        .chain(std::iter::once((BISECT_START, branch_name.as_bytes())))
    {
        let path = admin.join(path);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(operation_file_error(error)),
        };
        if operation_claim_file_matches(file, &path, expected, branch_name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn operation_claim_file_matches(
    file: std::fs::File,
    path: &Path,
    expected: &[u8],
    branch_name: &str,
) -> Result<bool, Error> {
    let mut reader = io::BufReader::new(file);
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take(MAX_OPERATION_CLAIM_LINE_BYTES + 1)
            .read_until(b'\n', &mut line)
            .map_err(operation_file_error)?;
        if read == 0 {
            return Ok(false);
        }
        if line.len() as u64 > MAX_OPERATION_CLAIM_LINE_BYTES {
            let detail = format!("{}: {OPERATION_CLAIM_LINE_TOO_LONG}", path.display());
            return Err(refused(branch_name, &detail));
        }
        if line.trim_ascii_end() == expected {
            return Ok(true);
        }
    }
}

fn operation_file_error(error: io::Error) -> Error {
    Error::Git { operation: REF_OPERATION, detail: error.to_string() }
}

pub(super) fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_owned(), detail: detail.to_owned() }
}

pub(crate) fn linked_worktree_has_changes(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    let repo = open_repository_path(linked.path())?;
    checkout_has_changes(repo, checkout_directory(linked)?, environment, untracked, submodules)
}

fn checkout_directory(linked: &Repository) -> Result<&Path, Error> {
    linked.workdir().ok_or_else(|| Error::Validation { reason: CHECKOUT_REQUIRED.to_owned() })
}

fn checkout_has_changes(
    mut repo: Repository,
    checkout: &Path,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    let git_error = |error| git_err(OPERATION, error);
    repo.set_workdir(checkout, false).map_err(git_error)?;
    let config = crate::caller_config::load_with(Some(&repo), environment, TRUST_CTIME)?;
    repo.set_config(&config).map_err(git_error)?;
    let mut index = repo.index().map_err(git_error)?;
    let mut options = DiffOptions::new();
    options.ignore_submodules(submodules == SubmoduleStatus::Ignore);
    let staged = repo
        .diff_tree_to_index(head_tree(&repo)?.as_ref(), Some(&index), Some(&mut options))
        .map_err(git_error)?;
    if staged.deltas().len() > 0 {
        return Ok(true);
    }
    if optional_config(config.get_bool(SPARSE_CHECKOUT_KEY), OPERATION)? == Some(true) {
        track_present_sparse_files(&mut index, checkout)?;
    }
    options
        .ignore_submodules(true)
        .include_untracked(untracked)
        .recurse_untracked_dirs(untracked)
        .include_ignored(untracked);
    let changed = with_clean_filters(&repo, environment, || {
        repo.diff_index_to_workdir(Some(&index), Some(&mut options)).map_err(git_error)
    })?;
    for delta in changed.deltas() {
        if is_worktree_change(&repo, &index, checkout, &delta)? {
            return Ok(true);
        }
    }
    submodules_have_changes(&index, checkout, environment, untracked, submodules)
}

fn track_present_sparse_files(index: &mut Index, checkout: &Path) -> Result<(), Error> {
    let skipped = IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
    let entries: Vec<_> =
        index.iter().filter(|entry| entry.flags_extended & skipped != 0).collect();
    for mut entry in entries {
        let path = std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?;
        match std::fs::symlink_metadata(checkout.join(path)) {
            Ok(_) => {
                entry.flags_extended &= !skipped;
                index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(cleanup_git_error(error)),
        }
    }
    Ok(())
}

fn is_worktree_change(
    repo: &Repository,
    index: &Index,
    checkout: &Path,
    delta: &DiffDelta<'_>,
) -> Result<bool, Error> {
    match (delta.status(), delta.old_file().path(), delta.new_file().path()) {
        (Delta::Deleted, Some(path), _) => {
            Ok(index.get_path(path, INDEX_STAGE_NORMAL).is_none_or(|entry| !is_hidden(&entry)))
        }
        (Delta::Ignored, _, Some(path)) => {
            let directory = delta
                .new_file()
                .path_bytes()
                .is_some_and(|bytes| bytes.ends_with(DIRECTORY_SUFFIX));
            Ok(directory
                && std::fs::exists(checkout.join(path).join(SUBMODULE_GIT_ENTRY))
                    .map_err(cleanup_git_error)?
                && !repo.is_path_ignored(path).map_err(|error| git_err(OPERATION, error))?)
        }
        (Delta::Ignored, _, None) => Ok(false),
        _ => Ok(true),
    }
}

pub(crate) fn is_hidden(entry: &IndexEntry) -> bool {
    entry.flags & IndexEntryFlag::VALID.bits() != 0
        || entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
}

fn submodules_have_changes(
    index: &Index,
    checkout: &Path,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<bool, Error> {
    Ok(dirty_submodule_path(index, checkout, environment, untracked, submodules)?.is_some())
}

fn dirty_submodule_path(
    index: &Index,
    checkout: &Path,
    environment: GitEnvironmentPolicy,
    untracked: bool,
    submodules: SubmoduleStatus,
) -> Result<Option<String>, Error> {
    if submodules == SubmoduleStatus::Ignore {
        return Ok(None);
    }
    for entry in index.iter().filter(|entry| entry.mode == GITLINK_MODE && !is_hidden(entry)) {
        let relative = std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?;
        let work_tree = checkout.join(relative);
        let Some(git_dir) = submodule_git_dir(&work_tree, &work_tree)? else {
            if std::fs::exists(&work_tree).map_err(cleanup_git_error)? {
                continue;
            }
            return Ok(Some(relative.to_owned()));
        };
        let module = open_module(&git_dir)?;
        if module_head(&module)? != Some(entry.id)
            || checkout_has_changes(module, &work_tree, environment, untracked, submodules)?
        {
            return Ok(Some(relative.to_owned()));
        }
    }
    Ok(None)
}

// see NGG-4366
pub(crate) fn first_dirty_submodule(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let checkout = checkout_directory(&repo)?;
    let index = repo.index().map_err(|err| git_err(OPERATION, err))?;
    dirty_submodule_path(&index, checkout, environment, true, SubmoduleStatus::Include)
}

pub(crate) fn cleanup_worktree_blocker(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
    submodules: SubmoduleStatus,
) -> Result<Option<CleanupWorktreeBlocker>, Error> {
    if linked_worktree_has_changes(linked, environment, true, submodules)? {
        return Ok(Some(CleanupWorktreeBlocker::Dirty));
    }
    let count = worktree_ignored_path_count(linked, submodules == SubmoduleStatus::Ignore)?;
    if count > 0 {
        return Ok(Some(CleanupWorktreeBlocker::Ignored { count }));
    }
    Ok(None)
}

fn refuse_worktree_cleanup_blocker(path: &str, blocker: CleanupWorktreeBlocker) -> Error {
    match blocker {
        CleanupWorktreeBlocker::Dirty => {
            Error::WorktreeRemoveDirty { worktree_path: path.to_owned() }
        }
        CleanupWorktreeBlocker::Ignored { count } => {
            Error::WorktreeRemoveIgnored { worktree_path: path.to_owned(), count }
        }
    }
}

pub(super) fn check_cleanup_worktree(
    linked: &Repository,
    path: &str,
    environment: GitEnvironmentPolicy,
    allow_ignored: bool,
    submodules: SubmoduleStatus,
) -> Result<(), Error> {
    refuse_nested_worktree(linked, Path::new(path))?;
    match cleanup_worktree_blocker(linked, environment, submodules)? {
        Some(CleanupWorktreeBlocker::Ignored { .. }) if allow_ignored => {}
        Some(blocker) => return Err(refuse_worktree_cleanup_blocker(path, blocker)),
        None => {}
    }
    check_submodule_work(linked, path, environment)
}

fn normalized_join(base: &Path, relative: &str) -> PathBuf {
    let mut joined = PathBuf::new();
    for component in base.join(relative).components() {
        match component {
            std::path::Component::ParentDir => {
                joined.pop();
            }
            std::path::Component::CurDir => {}
            other => joined.push(other),
        }
    }
    joined
}

fn submodule_git_dir(
    work_tree: &Path,
    original_work_tree: &Path,
) -> Result<Option<PathBuf>, Error> {
    let dot_git = work_tree.join(SUBMODULE_GIT_ENTRY);
    match std::fs::symlink_metadata(&dot_git) {
        Ok(metadata) if metadata.is_dir() => return Ok(Some(dot_git)),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
    let content = std::fs::read_to_string(&dot_git).map_err(cleanup_git_error)?;
    let relative = content
        .strip_prefix(GITDIR_FILE_PREFIX)
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: GITDIR_FILE_INVALID.to_owned() })?
        .trim_end();
    Ok(Some(normalized_join(original_work_tree, relative)))
}

fn open_module(git_dir: &Path) -> Result<Repository, Error> {
    Repository::open_bare(git_dir).map_err(|error| git_err(OPERATION, error))
}

fn module_head(module: &Repository) -> Result<Option<Oid>, Error> {
    match module.refname_to_id(HEAD_REFERENCE) {
        Ok(head) => Ok(Some(head)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(super) fn check_submodule_work(
    linked: &Repository,
    original_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let checkout = checkout_directory(linked)?;
    let unsaved = |module: &Repository| {
        submodule_history_block(module, linked.path(), checkout).map(|block| block.is_some())
    };
    let index = linked.index().map_err(|error| git_err(OPERATION, error))?;
    for entry in index.iter().filter(|entry| entry.mode == GITLINK_MODE) {
        let relative = std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?;
        let work_tree = checkout.join(relative);
        let original = Path::new(original_path).join(relative);
        let Some(git_dir) = submodule_git_dir(&work_tree, &original)? else {
            let admin = linked.path().join(MODULES_DIRECTORY).join(relative);
            let present = std::fs::exists(&admin).map_err(cleanup_git_error)?;
            if present && unsaved(&open_module(&admin)?)? {
                return Err(Error::WorktreeRemoveDirty { worktree_path: original_path.to_owned() });
            }
            continue;
        };
        let module = open_module(&git_dir)?;
        if checkout_has_changes(
            open_module(&git_dir)?,
            &work_tree,
            environment,
            true,
            SubmoduleStatus::Ignore,
        )? || module_head(&module)? != Some(entry.id)
            || unsaved(&module)?
        {
            return Err(Error::WorktreeRemoveDirty { worktree_path: original_path.to_owned() });
        }
    }
    Ok(())
}

pub(super) fn partial_failure(path: &str, branch_name: &str, detail: String) -> Error {
    Error::Git {
        operation: OPERATION,
        detail: format!(
            "cleanup of worktree '{path}' and branch '{branch_name}' did not complete: {detail}"
        ),
    }
}

pub(super) fn validate_linked_worktree_for_stage(
    checkout: &Path,
    branch_name: &str,
) -> Result<(), Error> {
    let mut directories = vec![checkout.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let metadata = std::fs::symlink_metadata(&directory).map_err(cleanup_git_error)?;
        if metadata.permissions().readonly() {
            return Err(refused(branch_name, READ_ONLY_CHECKOUT));
        }
        if path_is_immutable(&metadata) {
            return Err(refused(branch_name, IMMUTABLE_CHECKOUT));
        }
        for entry in std::fs::read_dir(&directory).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let metadata = std::fs::symlink_metadata(entry.path()).map_err(cleanup_git_error)?;
            if path_is_immutable(&metadata) {
                return Err(refused(branch_name, IMMUTABLE_CHECKOUT));
            }
            if metadata.is_dir() {
                directories.push(entry.path());
            }
        }
    }
    Ok(())
}
