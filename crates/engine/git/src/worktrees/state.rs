use super::*;
use shared_types::compare_names;
use text_sources::copy;

pub fn list_worktrees(repo_path: &str) -> Result<Vec<Worktree>, Error> {
    let repo = open_repository(repo_path)?;
    worktree_records(&repo)
}

pub fn current_worktree_branch(repo_path: &str) -> Result<WorktreeBranch, Error> {
    let repo = open_repository(repo_path)?;
    if repo.workdir().is_none() {
        return Err(worktree_err(CURRENT_WORKTREE_OPERATION, BARE_REPOSITORY_WORKTREE));
    }
    if crate::own_head::is_borrowed(&repo) {
        return Ok(match crate::own_head::own_branch(&repo)? {
            Some(name) => WorktreeBranch::Named(name),
            None => WorktreeBranch::Detached,
        });
    }
    let head = repo.head().map_err(|err| git_err(CURRENT_WORKTREE_OPERATION, err))?;
    if !head.is_branch() {
        return Ok(WorktreeBranch::Detached);
    }
    Ok(WorktreeBranch::Named(
        head.shorthand().map_err(|err| git_err(CURRENT_WORKTREE_OPERATION, err))?.to_owned(),
    ))
}

pub(super) fn worktree_records(repo: &Repository) -> Result<Vec<Worktree>, Error> {
    collect_worktree_records(repo, true)
}

pub(super) fn collect_worktree_records(
    repo: &Repository,
    sort_linked: bool,
) -> Result<Vec<Worktree>, Error> {
    let mut worktrees = Vec::new();

    if repo.workdir().is_some() {
        push_repository_worktree_record(&mut worktrees, repo, true)?;
    }

    if repo.is_worktree() {
        let main = main_repository(repo)?;
        // A bare main repository has no workdir of its own to record.
        if main.workdir().is_some() {
            push_repository_worktree_record(&mut worktrees, &main, false)?;
        }
    }

    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut linked = Vec::new();
    let mut seen: HashSet<String> = worktrees.iter().map(|record| record.path.clone()).collect();
    let mut seen_names = HashSet::new();
    for name in names.iter() {
        let name = worktree_name(name)?;
        seen_names.insert(name.to_string());
        if admin_worktree_access_denied(repo, name)? {
            let admin_path = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
            let record =
                unavailable_admin_record(&admin_path, WorktreeUnavailableReason::PermissionDenied)?;
            if seen.insert(record.path.clone()) {
                linked.push(record);
            }
            continue;
        }
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        let record = worktree_record(repo, &worktree)?;
        if seen.insert(record.path.clone()) {
            linked.push(record);
        }
    }
    let admin_root = repo.commondir().join(WORKTREE_ADMIN_DIR);
    match std::fs::read_dir(&admin_root) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(list_error)?;
                if !entry.file_type().map_err(list_error)?.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| invalid_worktree(LIST_OPERATION, INVALID_WORKTREE_NAME))?;
                if seen_names.contains(name) {
                    continue;
                }
                let reason = if admin_worktree_access_denied(repo, name)? {
                    WorktreeUnavailableReason::PermissionDenied
                } else {
                    WorktreeUnavailableReason::InvalidRepository
                };
                let record = unavailable_admin_record(&entry.path(), reason)?;
                if seen.insert(record.path.clone()) {
                    linked.push(record);
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(worktree_err(LIST_OPERATION, &err.to_string())),
    }
    if sort_linked {
        linked.sort_by(|left, right| {
            let ((left_branch, left_path), (right_branch, right_path)) =
                (worktree_sort_key(left), worktree_sort_key(right));
            compare_names(left_branch, right_branch)
                .then_with(|| compare_names(left_path, right_path))
        });
    }
    worktrees.extend(linked);

    Ok(worktrees)
}

fn unavailable_admin_record(
    admin_path: &Path,
    reason: WorktreeUnavailableReason,
) -> Result<Worktree, Error> {
    Ok(Worktree {
        path: path_as_string(admin_path, LIST_OPERATION)?,
        branch_name: None,
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: Some(reason),
    })
}

fn worktree_sort_key(worktree: &Worktree) -> (&str, &str) {
    let branch_name = match worktree.branch_name.as_deref() {
        Some(name) => name,
        None => DETACHED_WORKTREE_SORT_KEY,
    };
    (branch_name, worktree.path.as_str())
}

pub fn current_worktree_path(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    match repo.workdir() {
        Some(workdir) => Ok(Some(path_as_string(
            &canonicalize_path(workdir, CURRENT_WORKTREE_OPERATION)?,
            CURRENT_WORKTREE_OPERATION,
        )?)),
        None => Ok(None),
    }
}

pub fn get_worktree_states_with_hook(
    repo_path: &str,
    paths: &[String],
    before_status: impl Fn(&Path) -> Result<(), Error>,
    read_status: &WorktreeStatusReader,
    checkpoint: &(dyn Fn() -> Result<(), Error> + Sync),
) -> Result<Vec<WorktreeStateRead>, Error> {
    validate_worktree_state_paths(paths)?;
    let repo = open_repository(repo_path)?;
    let current = repo
        .workdir()
        .map(|path| {
            canonicalize_path(path, STATE_OPERATION)
                .and_then(|path| path_as_string(&path, STATE_OPERATION))
        })
        .transpose()?;
    let records: HashMap<String, Worktree> = collect_worktree_records(&repo, false)?
        .into_iter()
        .map(|record| (record.path.clone(), record))
        .collect();
    let records = &records;
    let current = current.as_deref();
    let binding = crate::repository::capture_repository_binding();
    let mut states = Vec::with_capacity(paths.len());
    for batch in paths.chunks(WORKTREE_STATE_PARALLELISM) {
        let prepared = batch
            .iter()
            .map(|path| {
                let prepared = prepare_state_read(path, records, current)?;
                if let PreparedStateRead::Pending(resolved) = &prepared {
                    before_status(Path::new(resolved))?;
                }
                Ok(prepared)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let joined = thread::scope(|scope| {
            prepared
                .iter()
                .filter_map(|item| match item {
                    PreparedStateRead::Pending(resolved) => Some(resolved),
                    PreparedStateRead::Settled(_) => None,
                })
                .map(|resolved| {
                    let binding = binding.clone();
                    scope.spawn(move || {
                        crate::repository::enter_repository_binding(binding);
                        let read = read_worktree_state(
                            records,
                            current,
                            resolved,
                            read_status,
                            checkpoint,
                        );
                        (read, crate::repository::take_read_open_time())
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|handle| handle.join())
                .collect::<Vec<_>>()
        });
        let mut reads = Vec::with_capacity(joined.len());
        for outcome in joined {
            let (read, open_time) =
                outcome.map_err(|_| worktree_err(STATE_OPERATION, WORKTREE_STATE_THREAD_FAILED))?;
            crate::repository::add_read_open_time(open_time);
            reads.push(read);
        }
        let mut reads = reads.into_iter();
        for item in prepared {
            states.push(match item {
                PreparedStateRead::Settled(state) => *state,
                PreparedStateRead::Pending(_) => reads
                    .next()
                    .ok_or_else(|| worktree_err(STATE_OPERATION, WORKTREE_STATE_THREAD_FAILED))??,
            });
        }
    }
    Ok(states)
}

fn prepare_state_read(
    path: &str,
    records: &HashMap<String, Worktree>,
    current: Option<&str>,
) -> Result<PreparedStateRead, Error> {
    let resolved = match current {
        Some(root) => resolve_state_read_path(Path::new(root), path),
        None => PathBuf::from(path),
    };
    let mut resolved = path_as_string(&resolved, STATE_OPERATION)?;
    if records
        .get(&resolved)
        .is_some_and(|record| !record.prunable && record.unavailable_reason.is_none())
    {
        match Path::new(&resolved).canonicalize() {
            Ok(canonical) => resolved = path_as_string(&canonical, STATE_OPERATION)?,
            Err(error) => {
                return Ok(PreparedStateRead::Settled(Box::new(WorktreeStateRead {
                    path: resolved.clone(),
                    state: None,
                    error: Some(worktree_err(STATE_OPERATION, &error.to_string()).to_string()),
                    unavailable_reason: Some(worktree_unavailable_reason(Path::new(&resolved))),
                })));
            }
        }
    }
    Ok(PreparedStateRead::Pending(resolved))
}

fn read_worktree_state(
    records: &HashMap<String, Worktree>,
    current: Option<&str>,
    resolved: &String,
    read_status: &WorktreeStatusReader,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<WorktreeStateRead, Error> {
    let result = match records.get(resolved) {
        Some(record) => {
            let status = if record.prunable || record.unavailable_reason.is_some() {
                Ok(unavailable_status())
            } else {
                directory_missing(Path::new(&resolved), STATE_OPERATION).and_then(|missing| {
                    if missing {
                        Err(Error::RepositoryPathUnavailable { path: PathBuf::from(&resolved) })
                    } else {
                        with_admitted_worktree(Path::new(&resolved), STATE_OPERATION, || {
                            read_status(resolved, checkpoint)
                        })
                    }
                })
            };
            status.map(|status| WorktreeState {
                cleanup_recovery: Vec::new(),
                worktree: Worktree {
                    is_current: current == Some(resolved.as_str()),
                    ..record.clone()
                },
                status,
            })
        }
        None => Err(invalid_worktree(STATE_OPERATION, NO_MATCHING_WORKTREE)),
    };
    match result {
        Ok(state) => Ok(WorktreeStateRead {
            path: resolved.clone(),
            state: Some(state),
            error: None,
            unavailable_reason: None,
        }),
        Err(error @ (Error::RepositoryMetadataChanged { .. } | Error::JobCancelled { .. })) => {
            Err(error)
        }
        Err(error) => Ok(WorktreeStateRead {
            path: resolved.clone(),
            state: None,
            error: Some(error.to_string()),
            unavailable_reason: (error.is_repository_unavailable()
                || matches!(
                    error,
                    Error::RepositoryPathUnavailable { .. }
                        | Error::PreviewSourceUnavailable { .. }
                        | Error::Repo { .. }
                        | Error::Validation { .. }
                        | Error::Git { .. }
                ))
            .then(|| worktree_unavailable_reason(Path::new(&resolved))),
        }),
    }
}

fn resolve_state_read_path(root: &Path, input: &str) -> PathBuf {
    let path = Path::new(input);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let mut resolved = root.to_path_buf();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(segment) => resolved.push(segment),
            Component::RootDir | Component::Prefix(_) => return path.to_path_buf(),
        }
    }
    resolved
}

pub fn validate_worktree_state_paths(paths: &[String]) -> Result<(), Error> {
    if paths.len() > MAX_WORKTREE_STATE_PATHS {
        return Err(Error::Validation {
            reason: format!(
                "worktree state requests accept at most {MAX_WORKTREE_STATE_PATHS} paths"
            ),
        });
    }
    let unique_paths: HashSet<&String> = paths.iter().collect();
    if unique_paths.len() != paths.len() {
        return Err(Error::Validation {
            reason: "worktree state requests must not contain duplicate paths".to_owned(),
        });
    }
    Ok(())
}

pub(super) fn unavailable_record_at<'a>(
    records: &'a [Worktree],
    path: &str,
) -> Option<&'a Worktree> {
    records.iter().find(|record| record.path == path && record.unavailable_reason.is_some())
}

pub fn get_worktree_state(repo_path: &str, worktree_path: &str) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let records = worktree_records(&repo)?;
    if let Some(record) = unavailable_record_at(&records, worktree_path) {
        return Ok(WorktreeState {
            cleanup_recovery: Vec::new(),
            worktree: record.clone(),
            status: unavailable_status(),
        });
    }
    let target_path = resolve_worktree_path(&repo, worktree_path, STATE_OPERATION)?;

    if let Some(current_path) = repo.workdir()
        && paths_match(current_path, &target_path)?
    {
        return repository_worktree_state(&repo, true);
    }

    if repo.is_worktree() {
        let main = main_repository(&repo)?;
        if paths_match(&repository_workdir(&main)?, &target_path)? {
            return repository_worktree_state(&main, false);
        }
    }

    let worktree = find_worktree_at_path(&repo, &target_path)?;
    worktree_state(&repo, &worktree)
}

pub(super) fn find_worktree_at_path(
    repo: &Repository,
    target_path: &Path,
) -> Result<GitWorktree, Error> {
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    for name in names.iter() {
        let name = worktree_name(name)?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        if worktree.path() == target_path {
            return Ok(worktree);
        }
        if linked_worktree_access_denied(repo, &worktree)? {
            continue;
        }
        if paths_match(worktree.path(), target_path)? {
            return Ok(worktree);
        }
    }

    Err(invalid_worktree(FIND_OPERATION, NO_MATCHING_WORKTREE))
}

pub(crate) fn worktree_state(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<WorktreeState, Error> {
    worktree_state_with(repo, worktree, get_repository_status)
}

pub(crate) fn worktree_state_without_status(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<WorktreeState, Error> {
    worktree_state_with(repo, worktree, |_| Ok(unavailable_status()))
}

pub(super) fn removal_state(
    repo: &Repository,
    worktree: &GitWorktree,
    scanned: &mut bool,
) -> Result<WorktreeState, Error> {
    worktree_state_with(repo, worktree, |path| {
        *scanned = true;
        crate::status::get_worktree_status(path)
    })
}

fn worktree_state_with(
    repo: &Repository,
    worktree: &GitWorktree,
    read_status: impl FnOnce(&str) -> Result<RepositoryStatus, Error>,
) -> Result<WorktreeState, Error> {
    let worktree_path = worktree.path();
    let mut record = worktree_record(repo, worktree)?;
    record.is_current = match repo.workdir() {
        Some(current_path) if record.unavailable_reason.is_none() => {
            paths_match(worktree_path, current_path)?
        }
        _ => false,
    };
    // A pruned/moved worktree directory yields a typed empty
    if record.prunable
        || record.unavailable_reason.is_some()
        || directory_missing(worktree_path, STATE_OPERATION)?
    {
        return Ok(unavailable_state(record));
    }
    let path = record.path.clone();
    let status = with_admitted_worktree(Path::new(&path), STATE_OPERATION, || read_status(&path))?;

    Ok(WorktreeState { cleanup_recovery: Vec::new(), worktree: record, status })
}

pub(super) fn unavailable_state(worktree: Worktree) -> WorktreeState {
    WorktreeState { cleanup_recovery: Vec::new(), worktree, status: unavailable_status() }
}

fn unavailable_status() -> shared_types::RepositoryStatus {
    shared_types::RepositoryStatus {
        head: None,
        head_sha: None,
        detached: false,
        merge_state: None,
        jujutsu: false,
        lore: false,
        stale: false,
        entries: Vec::new(),
    }
}

pub(super) fn registration_prunable(worktree: &GitWorktree) -> Result<bool, Error> {
    if worktree.is_prunable(None).map_err(|err| git_err(PRUNE_OPERATION, err))? {
        return Ok(true);
    }
    if !directory_missing(worktree.path(), PRUNE_OPERATION)? {
        return Ok(false);
    }
    let status = worktree.is_locked().map_err(|err| git_err(PRUNE_OPERATION, err))?;
    Ok(matches!(status, WorktreeLockStatus::Unlocked))
}

pub(super) fn worktree_record(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<Worktree, Error> {
    let (locked, lock_reason, lock_unavailable) = match worktree.is_locked() {
        Ok(WorktreeLockStatus::Unlocked) => (false, None, false),
        Ok(WorktreeLockStatus::Locked(reason)) => (true, reason, false),
        Err(error) => {
            eprintln!("worktree lock state unavailable: {}: {error}", worktree.path().display());
            (false, None, true)
        }
    };
    if linked_worktree_access_denied(repo, worktree)? {
        let name =
            worktree.name().map_err(|err| git_err(STATE_OPERATION, err))?.ok_or_else(|| {
                invalid_worktree(STATE_OPERATION, copy::MISSING_WORKTREE_NAME_GIT_ENGINE)
            })?;
        let (branch_name, head_oid) = if admin_worktree_access_denied(repo, name)? {
            (None, None)
        } else {
            match admin_head_details(repo, worktree) {
                Ok(details) => details,
                Err(error @ (Error::Worktree { .. } | Error::Git { .. })) => {
                    eprintln!(
                        "worktree metadata unavailable: {}: {error}",
                        worktree.path().display()
                    );
                    (None, None)
                }
                Err(error) => return Err(error),
            }
        };
        return Ok(Worktree {
            path: path_as_string(worktree.path(), STATE_OPERATION)?,
            branch_name,
            head_oid,
            locked,
            lock_reason,
            prunable: false,
            is_current: false,
            unavailable_reason: Some(WorktreeUnavailableReason::PermissionDenied),
        });
    }
    let (prunable, metadata_unavailable) = match worktree.is_prunable(None) {
        Ok(prunable) => (prunable, false),
        Err(error) => {
            eprintln!("worktree prune state unavailable: {}: {error}", worktree.path().display());
            (false, true)
        }
    };
    let missing = directory_missing(worktree.path(), STATE_OPERATION)?;
    let ((branch_name, head_oid), head_unavailable) = match admin_head_details(repo, worktree) {
        Ok(details) => (details, false),
        Err(error @ (Error::Worktree { .. } | Error::Git { .. })) => {
            eprintln!("worktree metadata unavailable: {}: {error}", worktree.path().display());
            ((None, None), true)
        }
        Err(error) => return Err(error),
    };
    let canonical = if prunable || missing {
        worktree.path().to_path_buf()
    } else {
        canonicalize_path(worktree.path(), STATE_OPERATION)?
    };
    let prunable = prunable || (missing && !locked);
    let unavailable_reason = if missing {
        Some(WorktreeUnavailableReason::Missing)
    } else if lock_unavailable
        || metadata_unavailable
        || head_unavailable
        || prunable
        || gitlink_target_missing(worktree.path())?
    {
        Some(worktree_unavailable_reason(worktree.path()))
    } else {
        None
    };
    Ok(Worktree {
        path: path_as_string(&canonical, STATE_OPERATION)?,
        branch_name,
        head_oid,
        locked,
        lock_reason,
        prunable,
        is_current: false,
        unavailable_reason,
    })
}

fn worktree_unavailable_reason(path: &Path) -> WorktreeUnavailableReason {
    crate::repository_unavailable_reason(path).into()
}

fn repository_worktree_state(repo: &Repository, is_current: bool) -> Result<WorktreeState, Error> {
    let path = path_as_string(
        &canonicalize_path(&repository_workdir(repo)?, STATE_OPERATION)?,
        STATE_OPERATION,
    )?;
    let status =
        with_admitted_worktree(Path::new(&path), STATE_OPERATION, || get_repository_status(&path))?;

    Ok(WorktreeState {
        cleanup_recovery: Vec::new(),
        worktree: repository_worktree_record(repo, is_current)?,
        status,
    })
}

fn repository_worktree_record(repo: &Repository, is_current: bool) -> Result<Worktree, Error> {
    let (branch_name, head_oid) = head_details(repo)?;

    Ok(Worktree {
        path: path_as_string(
            &canonicalize_path(&repository_workdir(repo)?, STATE_OPERATION)?,
            STATE_OPERATION,
        )?,
        branch_name,
        head_oid,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current,
        unavailable_reason: None,
    })
}

fn gitlink_target_missing(worktree: &Path) -> Result<bool, Error> {
    let Ok(link) = std::fs::read_to_string(worktree.join(GITLINK_FILE)) else {
        return Ok(true);
    };
    let Some(target) = link.trim().strip_prefix(GITDIR_PREFIX) else {
        return Ok(true);
    };
    directory_missing(&worktree.join(target.trim()), STATE_OPERATION)
}

pub(crate) fn linked_worktree_access_denied(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<bool, Error> {
    let name = worktree
        .name()
        .map_err(|err| git_err(STATE_OPERATION, err))?
        .ok_or_else(|| invalid_worktree(STATE_OPERATION, copy::MISSING_WORKTREE_NAME_GIT_ENGINE))?;
    if admin_worktree_access_denied(repo, name)? {
        return Ok(true);
    }
    file_access_denied(&worktree.path().join(GITLINK_FILE))
}

pub(crate) fn admin_worktree_access_denied(repo: &Repository, name: &str) -> Result<bool, Error> {
    let directory = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    match std::fs::read_dir(&directory) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(worktree_err(STATE_OPERATION, &err.to_string())),
    }
    let paths =
        [directory.join(COMMONDIR_FILE), directory.join(GITDIR_FILE), directory.join(HEAD_FILE)];
    for path in paths {
        if file_access_denied(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn file_access_denied(path: &Path) -> Result<bool, Error> {
    match std::fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(invalid_worktree(STATE_OPERATION, INVALID_WORKTREE_METADATA_FILE));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(worktree_err(STATE_OPERATION, &err.to_string())),
    }
    match std::fs::File::open(path) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Ok(true),
        Err(err) => Err(worktree_err(STATE_OPERATION, &err.to_string())),
    }
}

// A prunable worktree cannot be opened, so its branch comes from the
fn admin_head_details(
    repo: &Repository,
    worktree: &GitWorktree,
) -> Result<(Option<String>, Option<String>), Error> {
    let name = worktree
        .name()
        .map_err(|err| git_err(STATE_OPERATION, err))?
        .ok_or_else(|| invalid_worktree(STATE_OPERATION, copy::MISSING_WORKTREE_NAME_GIT_ENGINE))?;
    let head_path = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name).join(HEAD_FILE);
    let head = match std::fs::read_to_string(&head_path) {
        Ok(head) => head,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(err) => return Err(worktree_err(STATE_OPERATION, &err.to_string())),
    };
    let head = head.trim();
    let Some(reference) = head.strip_prefix(SYMBOLIC_REF_PREFIX) else {
        return match crate::validation::parse_repository_oid(repo, head) {
            Ok(oid) => Ok((None, Some(oid.to_string()))),
            Err(_) => Err(invalid_worktree(STATE_OPERATION, MALFORMED_WORKTREE_HEAD)),
        };
    };
    let branch_name = match reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(short) => short.to_string(),
        None => reference.to_string(),
    };
    let head_oid = match repo.refname_to_id(reference) {
        Ok(oid) => Some(oid.to_string()),
        Err(err) if err.code() == ErrorCode::NotFound => None,
        Err(err) => return Err(git_err(STATE_OPERATION, err)),
    };
    Ok((Some(branch_name), head_oid))
}

pub(super) fn head_details(repo: &Repository) -> Result<(Option<String>, Option<String>), Error> {
    if crate::own_head::is_borrowed(repo) {
        let own = crate::own_head::in_scope();
        return Ok(own.map_or((None, None), |own| (own.branch, own.commit)));
    }
    match repo.head() {
        Ok(head) => {
            let detached = repo.head_detached().map_err(|err| git_err(STATE_OPERATION, err))?;
            let head_oid = head.target().map(|oid| oid.to_string());
            let branch_name = if detached {
                None
            } else {
                Some(head.shorthand().map_err(|err| git_err(STATE_OPERATION, err))?.to_string())
            };
            Ok((branch_name, head_oid))
        }
        Err(err) if err.code() == ErrorCode::UnbornBranch || err.code() == ErrorCode::NotFound => {
            let branch = crate::switch::symbolic_head_branch(repo)
                .map_err(|err| git_err(STATE_OPERATION, err))?;
            Ok((branch, None))
        }
        Err(err) => Err(git_err(STATE_OPERATION, err)),
    }
}

pub(super) fn worktree_name(name: Result<&str, git2::Error>) -> Result<&str, Error> {
    name.map_err(|err| git_err(LIST_OPERATION, err))
}

pub(super) fn main_repository(repo: &Repository) -> Result<Repository, Error> {
    let git_dir = canonicalize_path(repo.path(), LIST_OPERATION)?;
    let commondir_path = git_dir.join(COMMONDIR_FILE);
    let commondir = std::fs::read_to_string(&commondir_path).map_err(list_error)?;
    let commondir = Path::new(commondir.trim_end_matches(['\r', '\n']));
    if commondir.as_os_str().is_empty() {
        return Err(invalid_worktree(LIST_OPERATION, INVALID_WORKTREE_COMMON_DIRECTORY));
    }

    let common_dir = if commondir.is_absolute() {
        canonicalize_path(commondir, LIST_OPERATION)?
    } else {
        canonicalize_path(&git_dir.join(commondir), LIST_OPERATION)?
    };
    if !git_dir.starts_with(&common_dir) {
        return Err(invalid_worktree(LIST_OPERATION, INVALID_WORKTREE_COMMON_DIRECTORY_LOCATION));
    }

    crate::repository::open_repository_directory(&common_dir, LIST_OPERATION)
}

fn push_repository_worktree_record(
    records: &mut Vec<Worktree>,
    repo: &Repository,
    is_current: bool,
) -> Result<(), Error> {
    let record = repository_worktree_record(repo, is_current)?;
    if !records.iter().any(|listed| listed.path == record.path) {
        records.push(record);
    }
    Ok(())
}
