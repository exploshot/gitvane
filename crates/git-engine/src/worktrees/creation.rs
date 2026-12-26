use super::*;

pub fn add_worktree(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_with_placement(
        repo_path,
        name,
        worktree_path,
        branch_name,
        WorktreePlacement::ContainedInRepository,
        environment,
    )
}

pub fn add_worktree_with_placement(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_with_placement_internal(
        repo_path,
        name,
        worktree_path,
        branch_name,
        AddPolicy {
            placement: AddPlacement::Public(placement),
            run_hook: true,
            environment,
            verify_run: None,
            reset_to: None,
        },
    )
}

fn add_worktree_with_placement_internal(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    policy: AddPolicy,
) -> Result<WorktreeState, Error> {
    let AddPolicy { placement, run_hook, environment, verify_run, reset_to } = policy;
    validate_worktree_name(name)?;
    validate_branch_name(branch_name)?;

    let repo = open_repository(repo_path)?;
    let reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    let change = OpenChange::begin(ADD_OPERATION)?;
    let target_path = resolve_add_worktree_path(&repo, worktree_path, placement)?;
    ensure_worktree_name_available(&repo, name)?;
    let admin_root_existed =
        !directory_missing(&repo.commondir().join(WORKTREE_ADMIN_DIR), ADD_OPERATION)?;
    let created_parents = missing_directories(&target_path)?;
    let parent = target_path
        .parent()
        .ok_or_else(|| invalid_worktree(ADD_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    let existed = target_path.is_dir();
    let prepared = std::fs::create_dir_all(parent)
        .and_then(|()| if existed { Ok(()) } else { std::fs::create_dir(&target_path) })
        .and_then(|()| std::fs::remove_dir(&target_path));
    if let Err(error) = prepared {
        let original = add_refused(&target_path, add_refusal(&error));
        return Err(with_rollback(original, rollback_directories(&created_parents)));
    }
    let mut rollback = AddRollback {
        name,
        branch_name,
        target: &target_path,
        created_parents: &created_parents,
        admin_root_existed,
        existed,
        created_branch: false,
        environment,
    };
    if let Some(BranchStart { start_point, force }) = reset_to {
        match create_branch_at_start(&repo, repo_path, branch_name, start_point, force, environment)
        {
            Ok(created) => rollback.created_branch = created,
            Err(err) => return Err(with_rollback(err, rollback_add(&repo, &rollback, true))),
        }
    }
    let (branch, created_branch) = match find_or_create_branch(&repo, branch_name, environment) {
        Ok(branch) => branch,
        Err(err) => {
            return Err(with_rollback(err, rollback_add(&repo, &rollback, true)));
        }
    };
    rollback.created_branch |= created_branch;
    if !matches!(placement, AddPlacement::Agent(_))
        && let Err(err) = require_worktree_branch_available(&repo, branch_name)
    {
        return Err(with_rollback(err, rollback_add(&repo, &rollback, true)));
    }
    let new_oid = match branch.get().peel_to_commit() {
        Ok(commit) => commit.id(),
        Err(err) => {
            return Err(with_rollback(
                git_err(ADD_OPERATION, err),
                rollback_add(&repo, &rollback, true),
            ));
        }
    };
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    if let Some(verify) = verify_run
        && let Err(error) = verify()
    {
        return Err(with_rollback(error, rollback_add(&repo, &rollback, true)));
    }
    let added = repo.worktree(name, &target_path, Some(&options));
    if let Some(verify) = verify_run
        && let Err(error) = verify()
    {
        return Err(with_rollback(error, rollback_add(&repo, &rollback, true)));
    }
    let worktree = match added {
        Ok(worktree) => worktree,
        Err(err) => {
            let preserve_paths = err.code() == ErrorCode::Exists;
            let original = if preserve_paths {
                git_err(ADD_OPERATION, err)
            } else {
                let reason = WorktreeAddRefusal::Failed(err.message().to_owned());
                disk_full_refusal(&target_path, add_refused(&target_path, reason))
            };
            return Err(with_rollback(original, rollback_add(&repo, &rollback, preserve_paths)));
        }
    };
    let git_dir = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if !matches!(placement, AddPlacement::Agent(_))
        && let Err(original) = check_out_new_worktree(&git_dir, environment)
    {
        let original = disk_full_refusal(&target_path, original);
        return Err(with_rollback(original, rollback_add(&repo, &rollback, false)));
    }
    if run_hook {
        drop(reservation);
        drop(change);
        let zero = crate::validation::repository_zero_oid(&repo)
            .map_err(|err| git_err(ADD_OPERATION, err))?;
        run_post_checkout_hook(&target_path, &git_dir, zero, new_oid, environment)?;
    }
    match worktree_state(&repo, &worktree) {
        Ok(state) => Ok(state),
        Err(original) if run_hook => Err(original),
        Err(original) => Err(with_rollback(original, rollback_add(&repo, &rollback, false))),
    }
}

pub fn add_worktree_from_start(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    start_point: &str,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_from_start_with_placement(
        repo_path,
        name,
        worktree_path,
        branch_name,
        BranchStart { start_point, force: false },
        WorktreePlacement::ContainedInRepository,
        environment,
    )
}

pub fn add_worktree_from_start_with_placement(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
    start: BranchStart,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_with_placement_internal(
        repo_path,
        name,
        worktree_path,
        branch_name,
        AddPolicy {
            placement: AddPlacement::Public(placement),
            run_hook: true,
            environment,
            verify_run: None,
            reset_to: Some(start),
        },
    )
}

pub fn add_worktree_at_revision(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    start_point: &str,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    add_worktree_at_revision_with_placement(
        repo_path,
        name,
        worktree_path,
        start_point,
        WorktreePlacement::ContainedInRepository,
        environment,
    )
}

pub fn add_detached_worktree(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    commit_oid: &str,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let oid = validated_oid(commit_oid)?;
    let repo = open_repository(repo_path)?;
    add_worktree_detached_at_revision(
        repo_path,
        &repo,
        name,
        worktree_path,
        oid,
        DetachedAddPolicy {
            placement: AddPlacement::Public(placement),
            environment,
            post_checkout: PostCheckoutHook::Run,
            verify_run: None,
        },
    )
}

pub(crate) fn add_detached_agent_worktree(
    repo_path: &str,
    run_id: AgentRunId,
    name: &str,
    worktree_path: &str,
    verify_run: &dyn Fn() -> Result<(), Error>,
) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|err| git_err(ADD_OPERATION, err))?;
    let commit = head.peel_to_commit().map_err(|err| git_err(ADD_OPERATION, err))?;
    add_worktree_detached_at_revision(
        repo_path,
        &repo,
        name,
        worktree_path,
        commit.id(),
        DetachedAddPolicy {
            placement: AddPlacement::Agent(run_id),
            environment: GitEnvironmentPolicy::ScrubInherited,
            post_checkout: PostCheckoutHook::Skip,
            verify_run: Some(verify_run),
        },
    )
}

pub(crate) fn prune_agent_worktree_registration(
    repo: &Repository,
    name: &str,
    path: &Path,
) -> Result<(), Error> {
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    let worktree = match repo.find_worktree(name) {
        Ok(worktree) => worktree,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
        Err(error) => return Err(git_err(PRUNE_OPERATION, error)),
    };
    if worktree.path() != path {
        return Ok(());
    }
    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(false);
    worktree.prune(Some(&mut options)).map_err(|error| git_err(PRUNE_OPERATION, error))
}

// A bare positional start point matches `git worktree add`'s own
pub fn add_worktree_at_revision_with_placement(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    start_point: &str,
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let start_is_branch_name =
        local_branch_name_is_valid(start_point).map_err(|err| git_err(ADD_OPERATION, err))?;
    if start_is_branch_name {
        match repo.find_branch(start_point, BranchType::Local) {
            Ok(_) => {
                return add_worktree_with_placement(
                    repo_path,
                    name,
                    worktree_path,
                    start_point,
                    placement,
                    environment,
                );
            }
            Err(err) if err.code() == ErrorCode::NotFound => {}
            Err(err) => return Err(git_err(ADD_OPERATION, err)),
        }
    }
    // Git resolves the start point as a revision before it ever
    match crate::revision::resolve_revision(repo_path, start_point) {
        Ok(resolved) => {
            let commit_oid = validated_oid(&resolved)?;
            add_worktree_detached_at_revision(
                repo_path,
                &repo,
                name,
                worktree_path,
                commit_oid,
                DetachedAddPolicy {
                    placement: AddPlacement::Public(placement),
                    environment,
                    post_checkout: PostCheckoutHook::Run,
                    verify_run: None,
                },
            )
        }
        Err(resolution_err) => {
            // Mirrors unique_tracking_name — no local branch, no
            if start_is_branch_name
                && let Some(tracking) = unique_tracking_branch(&repo, start_point)?
            {
                return add_worktree_from_tracking_branch(
                    &repo,
                    TrackingWorktree { repo_path, name, worktree_path, branch_name: start_point },
                    tracking,
                    placement,
                    environment,
                );
            }
            Err(resolution_err)
        }
    }
}

fn unique_tracking_branch<'repo>(
    repo: &'repo Repository,
    short_name: &str,
) -> Result<Option<(Branch<'repo>, String)>, Error> {
    let mut matches: Vec<(Branch<'repo>, String, String)> = Vec::new();
    let branches =
        repo.branches(Some(BranchType::Remote)).map_err(|err| git_err(ADD_OPERATION, err))?;
    for entry in branches {
        let (branch, _) = entry.map_err(|err| git_err(ADD_OPERATION, err))?;
        if branch.get().symbolic_target().map_err(|err| git_err(ADD_OPERATION, err))?.is_some() {
            continue;
        }
        let reference_name =
            branch.get().name().map(str::to_owned).map_err(|err| git_err(ADD_OPERATION, err))?;
        let Some(remote_qualified) = reference_name.strip_prefix(REMOTE_BRANCH_REF_PREFIX) else {
            continue;
        };
        // NotFound/Ambiguous are legitimate skips; anything else
        let remote_buf = match repo.branch_remote_name(&reference_name) {
            Ok(remote_buf) => remote_buf,
            Err(err) if err.code() == ErrorCode::NotFound || err.code() == ErrorCode::Ambiguous => {
                continue;
            }
            Err(err) => return Err(git_err(ADD_OPERATION, err)),
        };
        let remote = remote_buf.as_str().map_err(|err| git_err(ADD_OPERATION, err))?;
        let prefix = format!("{remote}/");
        let Some(local_short) = remote_qualified.strip_prefix(&prefix) else {
            continue;
        };
        if local_short != short_name {
            continue;
        }
        matches.push((branch, remote.to_string(), remote_qualified.to_string()));
    }
    select_tracking_branch(repo, matches)
}

fn select_tracking_branch<'repo>(
    repo: &'repo Repository,
    matches: Vec<(Branch<'repo>, String, String)>,
) -> Result<Option<(Branch<'repo>, String)>, Error> {
    if matches.len() == 1 {
        return Ok(matches
            .into_iter()
            .next()
            .map(|(branch, _, remote_qualified)| (branch, remote_qualified)));
    }
    if matches.is_empty() {
        return Ok(None);
    }
    // git's unique_tracking_name only gives up on an ambiguous short
    let Some(default_remote) = checkout_default_remote(repo)? else {
        return Ok(None);
    };
    let mut preferred: Vec<_> =
        matches.into_iter().filter(|(_, remote, _)| *remote == default_remote).collect();
    if preferred.len() != 1 {
        return Ok(None);
    }
    Ok(preferred.pop().map(|(branch, _, remote_qualified)| (branch, remote_qualified)))
}

fn checkout_default_remote(repo: &Repository) -> Result<Option<String>, Error> {
    let config = repo.config().map_err(|err| git_err(ADD_OPERATION, err))?;
    match config.get_string(CHECKOUT_DEFAULT_REMOTE_KEY) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(ADD_OPERATION, err)),
    }
}

fn add_worktree_from_tracking_branch(
    repo: &Repository,
    worktree: TrackingWorktree<'_>,
    (tracking, upstream): (Branch<'_>, String),
    placement: WorktreePlacement,
    environment: GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let TrackingWorktree { repo_path, name, worktree_path, branch_name } = worktree;
    validate_worktree_name(name)?;
    validate_branch_name(branch_name)?;
    resolve_add_worktree_path(repo, worktree_path, AddPlacement::Public(placement))?;
    ensure_worktree_name_available(repo, name)?;
    let commit = tracking.get().peel_to_commit().map_err(|err| git_err(ADD_OPERATION, err))?;
    let mut local =
        crate::ref_transaction::create_branch(repo, branch_name, commit.id(), environment)?;
    if let Err(err) = local.set_upstream(Some(upstream.as_str())) {
        let original = git_err(ADD_OPERATION, err);
        let cleanup = crate::ref_transaction::delete_branch(repo, &local, environment);
        return Err(with_rollback(original, cleanup));
    }
    match add_worktree_with_placement(
        repo_path,
        name,
        worktree_path,
        branch_name,
        placement,
        environment,
    ) {
        Ok(state) => Ok(state),
        Err(err) => Err(with_rollback(
            err,
            delete_created_branch_if_worktree_absent(repo, name, branch_name, environment),
        )),
    }
}

fn add_worktree_detached_at_revision(
    repo_path: &str,
    repo: &Repository,
    name: &str,
    worktree_path: &str,
    commit_oid: Oid,
    policy: DetachedAddPolicy,
) -> Result<WorktreeState, Error> {
    let DetachedAddPolicy { placement, environment, post_checkout, verify_run } = policy;
    // Validate before creating anything, so a refused add leaves no
    validate_worktree_name(name)?;
    resolve_add_worktree_path(repo, worktree_path, placement)?;
    ensure_worktree_name_available(repo, name)?;
    let commit = repo.find_commit(commit_oid).map_err(|err| git_err(ADD_OPERATION, err))?;
    let temp_branch_name = temporary_detach_branch_name()?;
    let change = OpenChange::begin(ADD_OPERATION)?;
    crate::ref_transaction::create_branch(repo, &temp_branch_name, commit.id(), environment)?;
    let state = match add_worktree_with_placement_internal(
        repo_path,
        name,
        worktree_path,
        &temp_branch_name,
        AddPolicy { placement, run_hook: false, environment, verify_run, reset_to: None },
    ) {
        Ok(state) => state,
        Err(err) => {
            let cleanup = if matches!(placement, AddPlacement::Agent(_)) {
                prune_agent_worktree_registration(repo, name, Path::new(worktree_path))
                    .and_then(|()| delete_created_branch(repo, &temp_branch_name, environment))
            } else {
                delete_created_branch(repo, &temp_branch_name, environment)
            };
            return Err(with_rollback(err, cleanup));
        }
    };
    let git_dir = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if let Err(error) =
        detach_worktree_head(repo, &git_dir, commit_oid, &temp_branch_name, environment)
    {
        return Err(with_rollback(
            error,
            rollback_detached_worktree(
                repo_path,
                &state.worktree.path,
                &temp_branch_name,
                environment,
            ),
        ));
    }
    if post_checkout == PostCheckoutHook::Run {
        drop(change);
        let zero = crate::validation::repository_zero_oid(repo)
            .map_err(|err| git_err(ADD_OPERATION, err))?;
        run_post_checkout_hook(
            Path::new(&state.worktree.path),
            &git_dir,
            zero,
            commit_oid,
            environment,
        )?;
    }
    let final_state = if matches!(placement, AddPlacement::Agent(_)) {
        repo.find_worktree(name)
            .map_err(|error| git_err(STATE_OPERATION, error))
            .and_then(|worktree| worktree_state(repo, &worktree))
    } else {
        get_worktree_state(repo_path, &state.worktree.path)
    };
    final_state.map_err(|error| {
        with_rollback(
            error,
            rollback_detached_worktree(
                repo_path,
                &state.worktree.path,
                &temp_branch_name,
                environment,
            ),
        )
    })
}

fn check_out_new_worktree(git_dir: &Path, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let repo = crate::repository::open_repository_directory(git_dir, ADD_OPERATION)?;
    crate::worktree_update::fill_new_worktree(&repo, environment)
        .map_err(|error| worktree_err(ADD_OPERATION, &error.to_string()))
}

pub(crate) fn run_post_checkout_hook(
    path: &Path,
    git_dir: &Path,
    old_oid: Oid,
    new_oid: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = crate::repository::open_repository_directory(git_dir, ADD_OPERATION)?;
    let config = crate::caller_config::load(Some(&repo), environment)?;
    let hooks_directory = match crate::git_environment::optional_config(
        config.get_path(crate::git_environment::HOOKS_PATH_CONFIG),
        ADD_OPERATION,
    )? {
        Some(configured) if configured.is_absolute() => configured,
        Some(configured) => path.join(configured),
        None => repo.commondir().join(DEFAULT_HOOK_DIRECTORY),
    };
    let hook = hooks_directory.join(POST_CHECKOUT_HOOK);
    #[cfg(unix)]
    match rustix::fs::access(&hook, Access::EXEC_OK) {
        Ok(()) => {}
        Err(Errno::NOENT | Errno::ACCESS) => return Ok(()),
        Err(err) => return Err(worktree_err(ADD_OPERATION, &err.to_string())),
    }
    #[cfg(not(unix))]
    match std::fs::metadata(&hook) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(worktree_err(ADD_OPERATION, "post-checkout hook is not a file")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(worktree_err(ADD_OPERATION, &err.to_string())),
    }
    let old_oid = old_oid.to_string();
    let new_oid = new_oid.to_string();
    let mut command = shared_types::child_environment::command(&hook);
    command
        .arg(&old_oid)
        .arg(&new_oid)
        .arg(BRANCH_CHECKOUT_FLAG)
        .current_dir(path)
        .stdin(Stdio::null());
    select_repository_location_without_selection(&mut command, environment);
    command.env(GIT_DIR_ENV, git_dir).env(GIT_WORK_TREE_ENV, path);
    command.stdout(Stdio::null());
    let captured =
        capture_drained_output(&mut command, ADD_OPERATION, None, MAX_GIT_DIAGNOSTIC_CHARS)?;
    git_command_output(captured.output)
}

fn git_command_output(output: std::process::Output) -> Result<(), Error> {
    if output.status.success() {
        return Ok(());
    }
    let detail: String = String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(MAX_GIT_DIAGNOSTIC_CHARS)
        .collect();
    if detail.is_empty() {
        Err(worktree_err(ADD_OPERATION, WORKTREE_COMMAND_FAILED))
    } else {
        Err(worktree_err(ADD_OPERATION, &detail))
    }
}

fn detach_worktree_head(
    repo: &Repository,
    git_dir: &Path,
    commit_oid: Oid,
    temp_branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let worktree_repo = crate::repository::open_repository_directory(git_dir, ADD_OPERATION)?;
    worktree_repo.set_head_detached(commit_oid).map_err(|err| git_err(ADD_OPERATION, err))?;
    delete_created_branch(repo, temp_branch_name, environment)
}

fn rollback_detached_worktree(
    repo_path: &str,
    worktree_path: &str,
    temp_branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let mut failures = Vec::new();
    if let Err(error) = remove_worktree(repo_path, worktree_path, FORCE_OVERRIDE_LOCKED) {
        failures.push(error.to_string());
    }
    match repo.find_branch(temp_branch_name, BranchType::Local) {
        Ok(_) => {
            if let Err(error) = delete_created_branch(&repo, temp_branch_name, environment) {
                failures.push(error.to_string());
            }
        }
        Err(err) if err.code() == ErrorCode::NotFound => {}
        Err(err) => failures.push(git_err(ADD_OPERATION, err).to_string()),
    }
    add_rollback_result(failures)
}

fn temporary_detach_branch_name() -> Result<String, Error> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| worktree_err(ADD_OPERATION, DETACH_TIMESTAMP_UNAVAILABLE))?;
    let sequence = NEXT_DETACH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    Ok(format!("{DETACH_BRANCH_PREFIX}{process}-{}-{sequence}", stamp.as_nanos()))
}

pub(crate) fn with_rollback(original: Error, rollback: Result<(), Error>) -> Error {
    match rollback {
        Ok(()) => original,
        Err(error) => Error::WorktreeRollbackFailed {
            original: Box::new(original),
            rollback_detail: error.to_string(),
        },
    }
}

fn rollback_add(
    repo: &Repository,
    rollback: &AddRollback<'_>,
    preserve_paths: bool,
) -> Result<(), Error> {
    let mut failures = Vec::new();
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(rollback.name);
    if !preserve_paths {
        match worktree_links_match(&admin, rollback.target) {
            Ok(true) => {
                for path in [&admin, rollback.target] {
                    if let Err(error) = remove_created_directory(path) {
                        failures.push(error.to_string());
                    }
                }
            }
            Ok(false) => {
                if let Err(error) = remove_unlinked_partial_add(&admin, rollback.target) {
                    failures.push(error.to_string());
                }
            }
            Err(error) => failures.push(error.to_string()),
        }
    }
    if !preserve_paths && !rollback.admin_root_existed {
        let admin_root = repo.commondir().join(WORKTREE_ADMIN_DIR);
        match directory_missing(&admin_root, ADD_OPERATION) {
            Ok(false) => {
                if let Err(error) = std::fs::remove_dir(&admin_root) {
                    failures.push(error.to_string());
                }
            }
            Ok(true) => {}
            Err(error) => failures.push(error.to_string()),
        }
    }
    if rollback.existed {
        match directory_missing(rollback.target, ADD_OPERATION) {
            Ok(true) => {
                if let Err(error) = std::fs::create_dir(rollback.target) {
                    failures.push(error.to_string());
                }
            }
            Ok(false) => {}
            Err(error) => failures.push(error.to_string()),
        }
    }
    if rollback.created_branch
        && let Err(error) = delete_created_branch(repo, rollback.branch_name, rollback.environment)
    {
        failures.push(error.to_string());
    }
    if let Err(error) = rollback_directories(rollback.created_parents) {
        failures.push(error.to_string());
    }
    add_rollback_result(failures)
}

fn remove_created_directory(path: &Path) -> Result<(), Error> {
    if directory_missing(path, PRUNE_OPERATION)? {
        return Ok(());
    }
    std::fs::remove_dir_all(path).map_err(prune_error)
}

pub(super) fn remove_unlinked_partial_add(admin: &Path, target: &Path) -> Result<(), Error> {
    if directory_missing(admin, PRUNE_OPERATION)? {
        return Ok(());
    }
    let gitlink = target.join(GITLINK_FILE);
    let ours =
        |link: &str| link.strip_prefix(GITDIR_PREFIX).is_some_and(|path| Path::new(path) == admin);
    let admin_link = read_worktree_link(&admin.join(GITDIR_FILE))?;
    if admin_link.as_ref().is_some_and(|link| !link.is_empty() && Path::new(link) != gitlink) {
        return Ok(());
    }
    let target_link = read_worktree_link(&gitlink)?;
    if target_link.as_ref().is_some_and(|link| !link.is_empty() && !ours(link)) {
        return Ok(());
    }
    if target_link.is_some() {
        std::fs::remove_file(&gitlink).map_err(prune_error)?;
    }
    let target_exists =
        present(std::fs::symlink_metadata(target))?.is_some_and(|metadata| metadata.is_dir());
    if target_exists {
        match std::fs::remove_dir(target) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => return Ok(()),
            Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
        }
    }
    let proven = admin_link.is_some() || target_link.is_some();
    let removed = if proven { std::fs::remove_dir_all(admin) } else { std::fs::remove_dir(admin) };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::DirectoryNotEmpty => {
            Err(prune_error(error))
        }
        _ => Ok(()),
    }
}

fn disk_full_refusal(path: &Path, error: Error) -> Error {
    if error.to_string().contains(DISK_FULL_DETAIL) {
        add_refused(path, WorktreeAddRefusal::DiskFull)
    } else {
        error
    }
}

fn add_refused(path: &Path, reason: WorktreeAddRefusal) -> Error {
    Error::WorktreeAddRefused { path: path.display().to_string(), reason }
}

fn add_refusal(error: &std::io::Error) -> WorktreeAddRefusal {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::DirectoryNotEmpty => WorktreeAddRefusal::FolderInUse,
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::AlreadyExists => {
            WorktreeAddRefusal::ParentUnavailable
        }
        ErrorKind::PermissionDenied => WorktreeAddRefusal::PermissionDenied,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => WorktreeAddRefusal::DiskFull,
        ErrorKind::ReadOnlyFilesystem => WorktreeAddRefusal::ReadOnly,
        _ => WorktreeAddRefusal::Failed(error.to_string()),
    }
}

fn delete_created_branch(
    repo: &Repository,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    repo.find_branch(branch_name, BranchType::Local)
        .map_err(|error| git_err(ADD_OPERATION, error))
        .and_then(|branch| crate::ref_transaction::delete_branch(repo, &branch, environment))
}

fn delete_created_branch_if_worktree_absent(
    repo: &Repository,
    name: &str,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    match repo.find_worktree(name) {
        Ok(worktree) => Err(Error::WorktreeBranchCheckedOut {
            branch_name: branch_name.to_owned(),
            worktree_path: path_as_string(worktree.path(), ADD_OPERATION)?,
        }),
        Err(error) if error.code() == ErrorCode::NotFound => {
            delete_created_branch(repo, branch_name, environment)
        }
        Err(error) => Err(git_err(ADD_OPERATION, error)),
    }
}

fn missing_directories(target: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut missing = Vec::new();
    let mut current = target
        .parent()
        .ok_or_else(|| invalid_worktree(ADD_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(current.to_path_buf());
                current = current.parent().ok_or_else(|| {
                    invalid_worktree(ADD_OPERATION, WORKTREE_PATH_HAS_NO_EXISTING_ANCESTOR)
                })?;
            }
            Err(error) => return Err(worktree_err(ADD_OPERATION, &error.to_string())),
        }
    }
    Ok(missing)
}

fn rollback_directories(created_parents: &[PathBuf]) -> Result<(), Error> {
    let mut failures = Vec::new();
    for directory in created_parents {
        match directory_missing(directory, ADD_OPERATION) {
            Ok(false) => {
                if let Err(error) = std::fs::remove_dir(directory) {
                    failures.push(error.to_string());
                }
            }
            Ok(true) => {}
            Err(error) => failures.push(error.to_string()),
        }
    }
    add_rollback_result(failures)
}

fn find_or_create_branch<'repo>(
    repo: &'repo Repository,
    branch_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(git2::Branch<'repo>, bool), Error> {
    match repo.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => Ok((branch, false)),
        Err(err) if err.code() == ErrorCode::NotFound => {
            let head = repo.head().map_err(|err| git_err(BRANCH_OPERATION, err))?;
            let commit = head.peel_to_commit().map_err(|err| git_err(BRANCH_OPERATION, err))?;
            crate::ref_transaction::create_branch(repo, branch_name, commit.id(), environment)
                .map(|branch| (branch, true))
        }
        Err(err) => Err(git_err(BRANCH_OPERATION, err)),
    }
}

fn create_branch_at_start(
    repo: &Repository,
    repo_path: &str,
    branch_name: &str,
    start_point: &str,
    force: bool,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    if force {
        require_worktree_branch_available(repo, branch_name)?;
    }
    let created = match repo.find_branch(branch_name, BranchType::Local) {
        Ok(_) => false,
        Err(error) if error.code() == ErrorCode::NotFound => true,
        Err(error) => return Err(git_err(ADD_OPERATION, error)),
    };
    // Creates the branch directly, unlike checkout::create_branch, so
    create_branch_at_revision(repo_path, repo, branch_name, start_point, force, environment)?;
    Ok(created)
}

// `worktree add` always targets a brand-new path, so any worktree
fn require_worktree_branch_available(repo: &Repository, branch_name: &str) -> Result<(), Error> {
    for worktree in worktree_records(repo)? {
        if worktree.branch_name.as_deref() == Some(branch_name) {
            return Err(Error::WorktreeBranchCheckedOut {
                branch_name: branch_name.to_string(),
                worktree_path: worktree.path,
            });
        }
    }
    Ok(())
}

fn ensure_worktree_name_available(repo: &Repository, name: &str) -> Result<(), Error> {
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    match std::fs::symlink_metadata(&admin) {
        Ok(_) => return Err(invalid_worktree(ADD_OPERATION, EXISTING_WORKTREE_NAME)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(worktree_err(ADD_OPERATION, &error.to_string())),
    }
    match repo.find_worktree(name) {
        Ok(_) => Err(invalid_worktree(ADD_OPERATION, EXISTING_WORKTREE_NAME)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(ADD_OPERATION, err)),
    }
}

fn add_rollback_result(failures: Vec<String>) -> Result<(), Error> {
    if failures.is_empty() {
        Ok(())
    } else {
        Err(worktree_err(ADD_OPERATION, &failures.join(BLOCKER_SEPARATOR)))
    }
}

fn resolve_add_worktree_path(
    repo: &Repository,
    input: &str,
    placement: AddPlacement,
) -> Result<PathBuf, Error> {
    let target = match placement {
        AddPlacement::Public(WorktreePlacement::ContainedInRepository) => {
            let target = validated_repo_path(repo, input)
                .map_err(|err| invalid_worktree(ADD_OPERATION, &err.to_string()))?;
            canonicalize_missing_target(&target, ADD_OPERATION)?
        }
        AddPlacement::Public(WorktreePlacement::UserChosenPath) => {
            resolve_user_chosen_path(repo, input, ADD_OPERATION)?
        }
        AddPlacement::Public(WorktreePlacement::OutsideRepository) => {
            resolve_outside_repository_path(repo, input, ADD_OPERATION)?
        }
        AddPlacement::Agent(run_id) => {
            let expected = agent_checkout_path(repo, run_id)?;
            if Path::new(input) != expected {
                return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA));
            }
            let target = canonicalize_missing_target(&expected, ADD_OPERATION)?;
            if target != expected {
                return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA));
            }
            target
        }
    };
    match placement {
        AddPlacement::Agent(_) => reject_registered_agent_target(repo, &target)?,
        AddPlacement::Public(public) => reject_conflicting_worktree_path(
            &worktree_records(repo)?,
            &target,
            matches!(public, WorktreePlacement::OutsideRepository),
        )?,
    }
    let gitdir = if repo.is_worktree() {
        let main = main_repository(repo)?;
        canonicalize_path(main.path(), ADD_OPERATION)?
    } else {
        canonicalize_path(repo.path(), ADD_OPERATION)?
    };
    let root = canonicalize_path(&repository_workdir(repo)?, ADD_OPERATION)?;
    if (target.starts_with(&gitdir) && !matches!(placement, AddPlacement::Agent(_)))
        || target == root
    {
        return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA));
    }
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            Err(add_refused(&target, WorktreeAddRefusal::FolderInUse))
        }
        Ok(_) => {
            let mut entries = std::fs::read_dir(&target).map_err(add_error)?;
            if entries.next().is_some() {
                return Err(add_refused(&target, WorktreeAddRefusal::FolderInUse));
            }
            Ok(target)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(worktree_err(ADD_OPERATION, &error.to_string())),
    }
}

pub(super) fn resolve_user_chosen_path(
    repo: &Repository,
    input: &str,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    let input_path = checked_input_path(input, operation)?;
    let root = canonicalize_path(&repository_workdir(repo)?, operation)?;
    let candidate =
        if input_path.is_absolute() { input_path.to_path_buf() } else { root.join(input_path) };
    canonicalize_missing_target(&candidate, operation)
}

fn resolve_outside_repository_path(
    repo: &Repository,
    input: &str,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    let input_path = checked_input_path(input, operation)?;
    if input_path.components().any(|component| component == Component::ParentDir) {
        return Err(invalid_worktree(operation, WORKTREE_PATH_TRAVERSAL));
    }
    let root = main_checkout_root(repo, operation)?;
    let candidate = if input_path.is_absolute() {
        input_path.to_path_buf()
    } else {
        root.parent()
            .ok_or_else(|| invalid_worktree(operation, WORKTREE_PATH_HAS_NO_PARENT))?
            .join(input_path)
    };
    let target = canonicalize_missing_target(&candidate, operation)?;
    if target.starts_with(&root) {
        return Err(invalid_worktree(operation, WORKTREE_PATH_INSIDE_REPOSITORY));
    }
    Ok(target)
}

fn reject_registered_agent_target(repo: &Repository, target: &Path) -> Result<(), Error> {
    let expected_link = target.join(GITLINK_FILE);
    let Some(entries) = present(std::fs::read_dir(repo.commondir().join(WORKTREE_ADMIN_DIR)))?
    else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry.map_err(|err| worktree_err(ADD_OPERATION, &err.to_string()))?;
        if registered_gitlink(&entry.path())?.as_deref() != Some(expected_link.as_path()) {
            continue;
        }
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| worktree_err(ADD_OPERATION, WORKTREE_PATH_TARGETS_METADATA))?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        let record = worktree_record(repo, &worktree)?;
        return reject_conflicting_worktree_path(&[record], target, false);
    }
    Ok(())
}

fn registered_gitlink(admin: &Path) -> Result<Option<PathBuf>, Error> {
    let Some(bytes) = read_link_bytes(&admin.join(GITDIR_FILE), ADD_OPERATION)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_WORKTREE_LINK_BYTES {
        return Ok(None);
    }
    let link = Path::new(std::ffi::OsStr::from_bytes(bytes.trim_ascii_end()));
    let mut resolved = PathBuf::new();
    for component in canonicalize_path(admin, ADD_OPERATION)?.join(link).components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            other => resolved.push(other),
        }
    }
    Ok(Some(resolved))
}

fn reject_conflicting_worktree_path(
    records: &[Worktree],
    target: &Path,
    reject_nested: bool,
) -> Result<(), Error> {
    for record in records {
        let recorded = Path::new(&record.path);
        let registered = match record.unavailable_reason {
            Some(
                WorktreeUnavailableReason::Missing | WorktreeUnavailableReason::InvalidRepository,
            ) => canonicalize_missing_target_or_absent(recorded, ADD_OPERATION)?,
            Some(WorktreeUnavailableReason::PermissionDenied) | None => {
                Some(recorded.to_path_buf())
            }
        };
        if registered.as_deref() == Some(target) {
            return Err(Error::WorktreePathRegistered {
                operation: ADD_OPERATION,
                state: match record.unavailable_reason {
                    Some(WorktreeUnavailableReason::Missing) => WorktreePathState::Missing,
                    _ => WorktreePathState::Occupied,
                },
                worktree_path: record.path.clone(),
                branch_name: record.branch_name.clone(),
                head_oid: record.head_oid.clone(),
            });
        }
        if reject_nested && target.starts_with(recorded) {
            return Err(invalid_worktree(ADD_OPERATION, WORKTREE_PATH_INSIDE_LINKED_WORKTREE));
        }
    }
    Ok(())
}

pub(super) fn canonicalize_missing_target(
    candidate: &Path,
    operation: &'static str,
) -> Result<PathBuf, Error> {
    canonicalize_missing_target_or_absent(candidate, operation)?
        .ok_or_else(|| worktree_err(operation, WORKTREE_PATH_ANCESTOR_MISSING))
}

fn canonicalize_missing_target_or_absent(
    candidate: &Path,
    operation: &'static str,
) -> Result<Option<PathBuf>, Error> {
    let mut missing = Vec::new();
    let mut ancestor = candidate;
    loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = ancestor.file_name().ok_or_else(|| {
                    invalid_worktree(operation, WORKTREE_PATH_MUST_NAME_DIRECTORY)
                })?;
                missing.push(name.to_os_string());
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| invalid_worktree(operation, WORKTREE_PATH_HAS_NO_PARENT))?;
            }
            Err(error) if operation == ADD_OPERATION => {
                return Err(add_refused(candidate, add_refusal(&error)));
            }
            Err(error) => return Err(worktree_err(operation, &error.to_string())),
        }
    }
    let Some(mut resolved) = canonicalize_or_missing(ancestor, operation)? else {
        return Ok(None);
    };
    for name in missing.iter().rev() {
        resolved.push(name);
    }
    Ok(Some(resolved))
}
