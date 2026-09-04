use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

use git2::{Commit, Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{RebaseAction, RebaseExecution, RebasePause, RebasePlan, RebaseStep};
use tempfile::TempDir;

use crate::{repository::open_repository, validation::validated_oid};

const DETACHED_HEAD_REF: &str = "HEAD";
const REBASE_BUILD_STEP: &str = "build_plan";
const REBASE_PARSE_STEP: &str = "parse_plan";
const REBASE_EXECUTE_STEP: &str = "execute_plan";
const REBASE_CHERRY_PICK_STEP: &str = "cherry_pick";
const REBASE_AMEND_STEP: &str = "amend";
const SEQUENCER_DIRECTORY_PREFIX: &str = "ngg-rebase-sequencer-";
const REBASE_SESSION_FILE: &str = "ngg-rebase-session.json";
const SEQUENCER_MARKER_FILE: &str = ".ngg-rebase-sequencer";
const SEQUENCER_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v1";
const SQUASH_MESSAGE_SEPARATOR: &str = "\n\n";
const EMPTY_RANGE_DETAIL: &str = "the selected commit range contains no commits";
const INVALID_RANGE_DETAIL: &str = "the upstream commit must be an ancestor of the rebase head";
const MERGE_ACTION_DETAIL: &str = "merge commit replay is unsupported";
const DETACHED_HEAD_DETAIL: &str = "rebasing detached HEAD is unsupported";
const SOURCE_CHANGED_DETAIL: &str = "the source branch or tip changed during rebase";
const DIRTY_SOURCE_DETAIL: &str = "the source index or worktree has local changes";
const SESSION_VERSION: u32 = 1;
const INTERRUPTED_PICK_DETAIL: &str =
    "interrupted cherry-pick requires inspection of retained sequencer";
const SOURCE_INDEX_LOCK: &str = "index.lock";
const SOURCE_INDEX_LOCK_DETAIL: &str = "the source index is locked";
const RETAINED_SEQUENCER_HINT: &str = "retained sequencer";
const SESSION_VERSION_DETAIL: &str = "unsupported rebase session version";
const SESSION_MISMATCH_DETAIL: &str = "rebase pause does not match its session";
const SESSION_REPOSITORY_DETAIL: &str = "rebase session belongs to another repository";
const REBASE_CAS_STEP: &str = "compare_and_swap";
const REBASE_CHECKOUT_STEP: &str = "checkout";
const REBASE_REFLOG: &str = "rebase: apply sequencer result [NGG-50]";
const RECOVERY_REF_PREFIX: &str = "refs/ngg/rebase";
const RECOVERY_OLD_SUFFIX: &str = "original";
const RECOVERY_NEW_SUFFIX: &str = "result";
const SQUASH_POSITION_DETAIL: &str = "squash and fixup steps require a preceding applied commit";
const REWORD_MESSAGE_DETAIL: &str = "reword steps require a non-empty replacement message";
const UNEXPECTED_MESSAGE_DETAIL: &str = "only reword steps may include a replacement message";
const COMMIT_MESSAGE_DETAIL: &str = "a commit message must be valid UTF-8";
const CONFLICT_PATH_DETAIL: &str = "cherry-pick conflict did not identify a path";
const NON_UTF8_PATH_DETAIL: &str = "the repository git directory must be valid UTF-8";
const APPLIED_STEP_COUNT_DETAIL: &str = "the applied rebase step count exceeds the supported range";
const DURABLE_OBJECT_DETAIL: &str = "the durable object database returned an unexpected object id";
const INVALID_SEQUENCER_DIRECTORY_DETAIL: &str = "the retained sequencer directory is invalid";
const NO_APPLIED_COMMITS: usize = 0;
const MERGE_PARENT_THRESHOLD: usize = 1;
const NEXT_RANGE_POSITION: usize = 1;
const INITIAL_APPLIED_STEP_COUNT: u32 = 0;

struct RangeCommit {
    oid: Oid,
}

struct SequencerRepository {
    repository: Repository,
    directory: TempDir,
}

enum ReplayFailure {
    Conflict { commit_oid: String, paths: Vec<String> },
    Error(Error),
}

enum ReplayResult {
    Completed(RebaseExecution),
    Paused,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RebaseSession {
    version: u32,
    source_branch: String,
    phase: SessionPhase,
    source_git_dir: PathBuf,
    plan: RebasePlan,
    next_step_index: usize,
    applied_step_count: u32,
    edit_commit_oid: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum SessionPhase {
    Replay,
    Applying,
    Committing { head_oid: String },
    Conflict,
    Edit,
    Complete { head_oid: String },
}

impl From<Error> for ReplayFailure {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

pub fn build_rebase_plan(
    repo_path: &str,
    upstream_oid: &str,
    head_oid: &str,
) -> Result<RebasePlan, Error> {
    let repository = open_repository(repo_path)?;
    let upstream = parse_oid(upstream_oid)?;
    let head = parse_oid(head_oid)?;
    let range = commit_range(&repository, upstream, head, REBASE_BUILD_STEP)?;
    let steps = range
        .into_iter()
        .map(|commit| RebaseStep {
            action: RebaseAction::Pick,
            commit_oid: commit.oid.to_string(),
            message: None,
        })
        .collect();

    Ok(RebasePlan { upstream_oid: upstream.to_string(), head_oid: head.to_string(), steps })
}

pub fn parse_rebase_plan(repo_path: &str, plan: RebasePlan) -> Result<RebasePlan, Error> {
    let repository = open_repository(repo_path)?;
    validate_rebase_plan(&repository, &plan)?;
    Ok(plan)
}

pub fn execute_rebase_plan(repo_path: &str, plan: RebasePlan) -> Result<RebaseExecution, Error> {
    let source = open_repository(repo_path)?;
    let upstream = validate_rebase_plan(&source, &plan)?;
    let source_branch = source_branch(&source)?;
    validate_source_tip(&source, &source_branch, parse_oid(&plan.head_oid)?)?;
    require_clean_source(&source)?;
    let sequencer = SequencerRepository::new(&source, upstream)?;
    let mut session = RebaseSession {
        version: SESSION_VERSION,
        source_branch,
        phase: SessionPhase::Replay,
        source_git_dir: canonical_repository_path(&source)?,
        edit_commit_oid: plan.head_oid.clone(),
        plan,
        next_step_index: 0,
        applied_step_count: INITIAL_APPLIED_STEP_COUNT,
    };
    write_rebase_session(&sequencer.repository, &session)?;
    let path = sequencer.retain_for_pause()?;
    let repository = open_repository(path_to_str(&path)?)?;
    let result = run_session(&source, &repository, &path, &mut session);
    drop(repository);
    finish_session(result, &path)
}

pub fn continue_rebase_plan(repo_path: &str, pause: RebasePause) -> Result<RebaseExecution, Error> {
    let source = open_repository(repo_path)?;
    let path = validate_sequencer_path(&pause.sequencer_path)?;
    let repository = open_repository(path_to_str(&path)?)?;
    let mut session = read_rebase_session(&repository)?;
    validate_rebase_session(&source, &repository, &pause, &session)?;
    match session.phase {
        SessionPhase::Edit => {
            amend_edit_commit(&repository)?;
            session.phase = SessionPhase::Replay;
            write_rebase_session(&repository, &session)?;
        }
        SessionPhase::Conflict => {
            let index =
                repository.index().map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
            if index.has_conflicts() {
                return Err(Error::RebaseConflict {
                    commit_oid: session.edit_commit_oid.clone(),
                    paths: conflict_paths(&index)?,
                    sequencer_path: path,
                });
            }
            let step = session
                .plan
                .steps
                .get(session.next_step_index)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            let commit = repository
                .find_commit(parse_oid(&step.commit_oid)?)
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
            let head = apply_index(&repository, step, &commit)?;
            checkpoint_commit(&repository, &mut session, head)?;
            if matches!(session.phase, SessionPhase::Edit) {
                return paused_execution(&repository, &path, &session);
            }
        }
        SessionPhase::Committing { ref head_oid } => {
            let head = parse_oid(head_oid)?;
            finish_commit(&repository, &mut session, head)?;
            if matches!(session.phase, SessionPhase::Edit) {
                return paused_execution(&repository, &path, &session);
            }
        }
        SessionPhase::Applying => {
            return Err(rebase_error(REBASE_EXECUTE_STEP, INTERRUPTED_PICK_DETAIL));
        }
        SessionPhase::Replay | SessionPhase::Complete { .. } => {}
    }
    let result = run_session(&source, &repository, &path, &mut session);
    drop(repository);
    finish_session(result, &path)
}

fn run_session(
    source: &Repository,
    repository: &Repository,
    path: &Path,
    session: &mut RebaseSession,
) -> Result<RebaseExecution, Error> {
    let result = match &session.phase {
        SessionPhase::Complete { head_oid } => ReplayResult::Completed(RebaseExecution {
            sequencer_head_oid: head_oid.clone(),
            applied_step_count: session.applied_step_count,
            pause: None,
        }),
        _ => match replay_plan(repository, session) {
            Ok(result) => result,
            Err(ReplayFailure::Conflict { commit_oid, paths }) => {
                return Err(Error::RebaseConflict {
                    commit_oid,
                    paths,
                    sequencer_path: path.to_path_buf(),
                });
            }
            Err(ReplayFailure::Error(error)) => return Err(error),
        },
    };
    match result {
        ReplayResult::Completed(execution) => {
            session.phase =
                SessionPhase::Complete { head_oid: execution.sequencer_head_oid.clone() };
            write_rebase_session(repository, session)?;
            persist_rebase_result(
                source,
                repository,
                session,
                parse_oid(&execution.sequencer_head_oid)?,
            )?;
            Ok(execution)
        }
        ReplayResult::Paused => paused_execution(repository, path, session),
    }
}

fn finish_session(
    result: Result<RebaseExecution, Error>,
    path: &Path,
) -> Result<RebaseExecution, Error> {
    let execution = result.map_err(|error| match error {
        Error::Rebase { step, detail } => Error::Rebase {
            step,
            detail: format!("{detail}; {RETAINED_SEQUENCER_HINT}: {}", path.display()),
        },
        other => other,
    })?;
    if execution.pause.is_none() {
        fs::remove_dir_all(path)
            .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    }
    Ok(execution)
}

fn paused_execution(
    repository: &Repository,
    path: &Path,
    session: &RebaseSession,
) -> Result<RebaseExecution, Error> {
    let head = repository
        .head()
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
        .peel_to_commit()
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    Ok(RebaseExecution {
        sequencer_head_oid: head.id().to_string(),
        applied_step_count: session.applied_step_count,
        pause: Some(RebasePause {
            sequencer_path: path_to_string(path)?,
            edit_commit_oid: session.edit_commit_oid.clone(),
            next_step_index: rebase_step_index(session.next_step_index)?,
        }),
    })
}

pub fn cleanup_rebase_sequencer(sequencer_path: &Path) -> Result<(), Error> {
    let sequencer_path = validated_retained_sequencer_path(sequencer_path)?;
    fs::remove_dir_all(sequencer_path)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

impl SequencerRepository {
    fn new(source_repository: &Repository, upstream: Oid) -> Result<Self, Error> {
        let directory = tempfile::Builder::new()
            .prefix(SEQUENCER_DIRECTORY_PREFIX)
            .tempdir()
            .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
        let source_path = source_repository.path();
        let source_path = source_path
            .to_str()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, NON_UTF8_PATH_DETAIL))?;
        let repository = Repository::clone(source_path, directory.path())
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        repository
            .set_head_detached(upstream)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        {
            let upstream_commit = repository
                .find_commit(upstream)
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
            let upstream_tree =
                upstream_commit.tree().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
            let mut checkout = git2::build::CheckoutBuilder::new();
            checkout.force();
            repository
                .checkout_tree(upstream_tree.as_object(), Some(&mut checkout))
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        }
        write_sequencer_marker(directory.path())?;

        Ok(Self { repository, directory })
    }

    fn retain_for_pause(self) -> Result<PathBuf, Error> {
        let Self { repository, directory } = self;
        drop(repository);
        let path = directory.keep();
        validate_sequencer_path(path_to_str(&path)?)
    }
}

fn write_sequencer_marker(directory: &Path) -> Result<(), Error> {
    fs::write(directory.join(SEQUENCER_MARKER_FILE), SEQUENCER_MARKER_CONTENT)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn validated_retained_sequencer_path(sequencer_path: &Path) -> Result<PathBuf, Error> {
    let temporary_root = std::env::temp_dir()
        .canonicalize()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if !sequencer_path.is_absolute()
        || sequencer_path.components().any(|component| matches!(component, Component::ParentDir))
    {
        return Err(invalid_sequencer_path());
    }
    let sequencer_metadata =
        fs::symlink_metadata(sequencer_path).map_err(|_| invalid_sequencer_path())?;
    if !sequencer_metadata.is_dir() || sequencer_metadata.file_type().is_symlink() {
        return Err(invalid_sequencer_path());
    }
    let sequencer_path = sequencer_path.canonicalize().map_err(|_| invalid_sequencer_path())?;
    let parent = sequencer_path.parent().ok_or_else(invalid_sequencer_path)?;
    if parent != temporary_root {
        return Err(invalid_sequencer_path());
    }
    let name = sequencer_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid_sequencer_path)?;
    if !name.starts_with(SEQUENCER_DIRECTORY_PREFIX) {
        return Err(invalid_sequencer_path());
    }
    let marker_path = sequencer_path.join(SEQUENCER_MARKER_FILE);
    let marker_metadata =
        fs::symlink_metadata(&marker_path).map_err(|_| invalid_sequencer_path())?;
    if !marker_metadata.is_file() || marker_metadata.file_type().is_symlink() {
        return Err(invalid_sequencer_path());
    }
    let marker = fs::read_to_string(marker_path).map_err(|_| invalid_sequencer_path())?;
    if marker != SEQUENCER_MARKER_CONTENT {
        return Err(invalid_sequencer_path());
    }
    let repository = Repository::open(&sequencer_path).map_err(|_| invalid_sequencer_path())?;
    let workdir = repository.workdir().ok_or_else(invalid_sequencer_path)?;
    let workdir = workdir.canonicalize().map_err(|_| invalid_sequencer_path())?;
    if workdir != sequencer_path {
        return Err(invalid_sequencer_path());
    }
    Ok(sequencer_path)
}

fn invalid_sequencer_path() -> Error {
    Error::Validation { reason: INVALID_SEQUENCER_DIRECTORY_DETAIL.to_string() }
}

fn validate_rebase_plan(repository: &Repository, plan: &RebasePlan) -> Result<Oid, Error> {
    if plan.steps.is_empty() {
        return Err(Error::RebasePlanEmpty);
    }

    let upstream = parse_oid(&plan.upstream_oid)?;
    let head = parse_oid(&plan.head_oid)?;
    let range = commit_range(repository, upstream, head, REBASE_PARSE_STEP)?;
    let range_oids: HashSet<Oid> = range.iter().map(|commit| commit.oid).collect();
    let mut seen_oids = HashSet::new();
    let mut applied_commit_count = NO_APPLIED_COMMITS;
    for step in &plan.steps {
        let oid = parse_oid(&step.commit_oid)?;
        if !range_oids.contains(&oid) {
            return Err(Error::RebasePlanCommitOutsideRange { oid: oid.to_string() });
        }
        if !seen_oids.insert(oid) {
            return Err(Error::RebasePlanDuplicateCommit { oid: oid.to_string() });
        }

        validate_step_message(step)?;
        if requires_source_message(step.action) {
            let commit = repository
                .find_commit(oid)
                .map_err(|err| rebase_git_error(REBASE_PARSE_STEP, err))?;
            commit_message(&commit, REBASE_PARSE_STEP)?;
        }
        if matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup)
            && applied_commit_count == NO_APPLIED_COMMITS
        {
            return Err(rebase_error(REBASE_PARSE_STEP, SQUASH_POSITION_DETAIL));
        }
        if step.action != RebaseAction::Drop {
            applied_commit_count += NEXT_RANGE_POSITION;
        }
    }

    for commit in &range {
        if !seen_oids.contains(&commit.oid) {
            return Err(Error::RebasePlanMissingCommit { oid: commit.oid.to_string() });
        }
    }

    Ok(upstream)
}

fn commit_range(
    repository: &Repository,
    upstream: Oid,
    head: Oid,
    operation: &'static str,
) -> Result<Vec<RangeCommit>, Error> {
    repository.find_commit(upstream).map_err(|err| rebase_git_error(operation, err))?;
    repository.find_commit(head).map_err(|err| rebase_git_error(operation, err))?;
    if !repository
        .graph_descendant_of(head, upstream)
        .map_err(|err| rebase_git_error(operation, err))?
    {
        return Err(rebase_error(operation, INVALID_RANGE_DETAIL));
    }

    let mut walk = repository.revwalk().map_err(|err| rebase_git_error(operation, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|err| rebase_git_error(operation, err))?;
    walk.push(head).map_err(|err| rebase_git_error(operation, err))?;
    walk.hide(upstream).map_err(|err| rebase_git_error(operation, err))?;

    let mut range = Vec::new();
    for oid in walk {
        let oid = oid.map_err(|err| rebase_git_error(operation, err))?;
        let commit = repository.find_commit(oid).map_err(|err| rebase_git_error(operation, err))?;
        if commit.parent_count() > MERGE_PARENT_THRESHOLD {
            return Err(rebase_error(operation, format!("{MERGE_ACTION_DETAIL}: {oid}")));
        }
        range.push(RangeCommit { oid });
    }
    if range.is_empty() {
        return Err(rebase_error(operation, EMPTY_RANGE_DETAIL));
    }
    Ok(range)
}

fn replay_plan(
    repository: &Repository,
    session: &mut RebaseSession,
) -> Result<ReplayResult, ReplayFailure> {
    while session.next_step_index < session.plan.steps.len() {
        let step = session.plan.steps[session.next_step_index].clone();
        if step.action == RebaseAction::Drop {
            session.next_step_index += NEXT_RANGE_POSITION;
            write_rebase_session(repository, session)?;
            continue;
        }
        let oid = parse_oid(&step.commit_oid)?;
        let source_commit = repository
            .find_commit(oid)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        session.phase = SessionPhase::Applying;
        session.edit_commit_oid = oid.to_string();
        write_rebase_session(repository, session)?;
        repository
            .cherrypick(&source_commit, None)
            .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        let index =
            repository.index().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        if index.has_conflicts() {
            session.phase = SessionPhase::Conflict;
            session.edit_commit_oid = oid.to_string();
            write_rebase_session(repository, session)?;
            return Err(ReplayFailure::Conflict {
                commit_oid: oid.to_string(),
                paths: conflict_paths(&index)?,
            });
        }
        let head = apply_index(repository, &step, &source_commit)?;
        checkpoint_commit(repository, session, head)?;
        if matches!(session.phase, SessionPhase::Edit) {
            return Ok(ReplayResult::Paused);
        }
    }
    let head = repository
        .head()
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
        .peel_to_commit()
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    Ok(ReplayResult::Completed(RebaseExecution {
        sequencer_head_oid: head.id().to_string(),
        applied_step_count: session.applied_step_count,
        pause: None,
    }))
}

fn increment_applied(count: u32) -> Result<u32, Error> {
    count.checked_add(1).ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, APPLIED_STEP_COUNT_DETAIL))
}

fn apply_index(
    repository: &Repository,
    step: &RebaseStep,
    commit: &Commit<'_>,
) -> Result<Oid, Error> {
    match step.action {
        RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit => {
            commit_cherry_pick(repository, commit, step_message(step, commit)?)
        }
        RebaseAction::Squash | RebaseAction::Fixup => {
            amend_cherry_pick(repository, commit, step.action)
        }
        RebaseAction::Drop => Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL)),
    }
}

fn checkpoint_commit(
    repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    session.phase = SessionPhase::Committing { head_oid: head.to_string() };
    write_rebase_session(repository, session)?;
    finish_commit(repository, session, head)
}

fn finish_commit(
    repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let step = session
        .plan
        .steps
        .get(session.next_step_index)
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
    repository.set_head_detached(head).map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    repository.cleanup_state().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    session.phase =
        if step.action == RebaseAction::Edit { SessionPhase::Edit } else { SessionPhase::Replay };
    session.edit_commit_oid = step.commit_oid.clone();
    session.next_step_index += NEXT_RANGE_POSITION;
    session.applied_step_count = increment_applied(session.applied_step_count)?;
    write_rebase_session(repository, session)
}

fn amend_edit_commit(repository: &Repository) -> Result<(), Error> {
    let mut index = repository.index().map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let tree_oid = index.write_tree().map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let tree =
        repository.find_tree(tree_oid).map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let head = repository
        .head()
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?
        .peel_to_commit()
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    head.amend(Some(DETACHED_HEAD_REF), None, None, None, None, Some(&tree))
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    Ok(())
}

fn write_rebase_session(repository: &Repository, session: &RebaseSession) -> Result<(), Error> {
    let state = serde_json::to_vec(session)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(repository.path())
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .write_all(&state)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .persist(rebase_session_path(repository))
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    #[cfg(unix)]
    fs::File::open(repository.path())
        .and_then(|directory| directory.sync_all())
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    Ok(())
}

fn read_rebase_session(repository: &Repository) -> Result<RebaseSession, Error> {
    let state = std::fs::read(rebase_session_path(repository))
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    serde_json::from_slice(&state).map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn validate_rebase_session(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    pause: &RebasePause,
    session: &RebaseSession,
) -> Result<(), Error> {
    if session.version != SESSION_VERSION {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_VERSION_DETAIL));
    }
    validate_rebase_plan(source_repository, &session.plan)?;
    if canonical_repository_path(source_repository)? != session.source_git_dir {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_REPOSITORY_DETAIL));
    }
    let applied = session
        .plan
        .steps
        .iter()
        .take(session.next_step_index)
        .filter(|step| step.action != RebaseAction::Drop)
        .count();
    if session.next_step_index > session.plan.steps.len()
        || rebase_step_index(applied)? != session.applied_step_count
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    match &session.phase {
        SessionPhase::Conflict | SessionPhase::Applying | SessionPhase::Committing { .. } => {
            let step = session
                .plan
                .steps
                .get(session.next_step_index)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            if step.commit_oid != session.edit_commit_oid || step.action == RebaseAction::Drop {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Complete { head_oid } => {
            if session.next_step_index != session.plan.steps.len()
                || sequencer_repository
                    .refname_to_id(DETACHED_HEAD_REF)
                    .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
                    != parse_oid(head_oid)?
            {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Edit => {
            let previous = session
                .next_step_index
                .checked_sub(NEXT_RANGE_POSITION)
                .and_then(|position| session.plan.steps.get(position))
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            if previous.action != RebaseAction::Edit
                || previous.commit_oid != session.edit_commit_oid
            {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Replay => {}
    }
    let next_step_index = usize::try_from(pause.next_step_index)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    parse_oid(&pause.edit_commit_oid)?;
    if matches!(session.phase, SessionPhase::Complete { .. }) {
        let position = session
            .plan
            .steps
            .iter()
            .position(|step| step.commit_oid == pause.edit_commit_oid)
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
        if next_step_index <= session.next_step_index
            && (next_step_index == position || next_step_index == position + NEXT_RANGE_POSITION)
        {
            return Ok(());
        }
    }
    if next_step_index != session.next_step_index
        || pause.edit_commit_oid != session.edit_commit_oid
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    Ok(())
}

fn rebase_session_path(repository: &Repository) -> PathBuf {
    repository.path().join(REBASE_SESSION_FILE)
}

fn canonical_repository_path(repository: &Repository) -> Result<PathBuf, Error> {
    repository
        .path()
        .canonicalize()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn validate_sequencer_path(value: &str) -> Result<PathBuf, Error> {
    validated_retained_sequencer_path(Path::new(value))
}

fn path_to_str(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, NON_UTF8_PATH_DETAIL))
}

fn path_to_string(path: &Path) -> Result<String, Error> {
    Ok(path_to_str(path)?.to_string())
}

fn rebase_step_index(value: usize) -> Result<u32, Error> {
    u32::try_from(value).map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn conflict_paths(index: &git2::Index) -> Result<Vec<String>, Error> {
    let conflicts =
        index.conflicts().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    let mut paths = HashSet::new();
    for conflict in conflicts {
        let conflict = conflict.map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        insert_conflict_path(&mut paths, conflict.ancestor.as_ref())?;
        insert_conflict_path(&mut paths, conflict.our.as_ref())?;
        insert_conflict_path(&mut paths, conflict.their.as_ref())?;
    }
    let mut paths: Vec<_> = paths.into_iter().collect();
    paths.sort();
    if paths.is_empty() {
        return Err(rebase_error(REBASE_CHERRY_PICK_STEP, CONFLICT_PATH_DETAIL));
    }
    Ok(paths)
}

fn insert_conflict_path(
    paths: &mut HashSet<String>,
    entry: Option<&git2::IndexEntry>,
) -> Result<(), Error> {
    if let Some(entry) = entry {
        let path = std::str::from_utf8(&entry.path)
            .map_err(|err| rebase_error(REBASE_CHERRY_PICK_STEP, err.to_string()))?;
        paths.insert(path.to_string());
    }
    Ok(())
}

fn source_branch(repository: &Repository) -> Result<String, Error> {
    let head = repository.head().map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if !head.is_branch() {
        return Err(rebase_error(REBASE_CAS_STEP, DETACHED_HEAD_DETAIL));
    }
    head.name()
        .map(str::to_string)
        .ok_or_else(|| rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL))
}

fn validate_source_tip(repository: &Repository, branch: &str, expected: Oid) -> Result<(), Error> {
    if source_branch(repository)? != branch
        || repository.refname_to_id(branch).map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?
            != expected
    {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL));
    }
    Ok(())
}

fn require_clean_source(repository: &Repository) -> Result<(), Error> {
    let mut options = git2::StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).include_ignored(true);
    let statuses = repository
        .statuses(Some(&mut options))
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    if !statuses.is_empty() || repository.state() != git2::RepositoryState::Clean {
        return Err(rebase_error(REBASE_CHECKOUT_STEP, DIRTY_SOURCE_DETAIL));
    }
    Ok(())
}

fn checkout_matches(repository: &Repository, tree: &git2::Tree<'_>) -> Result<bool, Error> {
    let mut options = git2::DiffOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).include_ignored(true);
    let index_diff = repository
        .diff_tree_to_index(Some(tree), None, None)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let workdir_diff = repository
        .diff_index_to_workdir(None, Some(&mut options))
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    Ok(index_diff.deltas().len() == 0 && workdir_diff.deltas().len() == 0)
}

fn recovery_ref(repository: &Repository, suffix: &str) -> Result<String, Error> {
    let directory = repository.workdir().ok_or_else(invalid_sequencer_path)?;
    let name =
        directory.file_name().and_then(|name| name.to_str()).ok_or_else(invalid_sequencer_path)?;
    Ok(format!("{RECOVERY_REF_PREFIX}/{name}/{suffix}"))
}

fn persist_rebase_result(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    session: &RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let expected = parse_oid(&session.plan.head_oid)?;
    if source_branch(source_repository)? != session.source_branch {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL));
    }
    let mut transaction =
        source_repository.transaction().map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    transaction
        .lock_ref(DETACHED_HEAD_REF)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    transaction
        .lock_ref(&session.source_branch)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if source_branch(source_repository)? != session.source_branch {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL));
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
                return Err(rebase_error(REBASE_CAS_STEP, SESSION_MISMATCH_DETAIL));
            }
            true
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => return Err(rebase_git_error(REBASE_CAS_STEP, error)),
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
        return require_clean_source(source_repository);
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
    source_repository
        .reference(&original_ref, expected, true, REBASE_REFLOG)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    source_repository
        .reference(&result_ref, head, true, REBASE_REFLOG)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    let result_commit = source_repository
        .find_commit(head)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let result_tree =
        result_commit.tree().map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    transaction
        .set_target(&session.source_branch, head, Some(&result_commit.committer()), REBASE_REFLOG)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if !already_checked_out {
        match fs::symlink_metadata(source_repository.path().join(SOURCE_INDEX_LOCK)) {
            Ok(_) => return Err(rebase_error(REBASE_CHECKOUT_STEP, SOURCE_INDEX_LOCK_DETAIL)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(rebase_error(REBASE_CHECKOUT_STEP, error.to_string())),
        }
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.safe();
        source_repository
            .checkout_tree(result_tree.as_object(), Some(&mut checkout))
            .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    }
    if !checkout_matches(source_repository, &result_tree)? {
        return Err(rebase_error(REBASE_CHECKOUT_STEP, DIRTY_SOURCE_DETAIL));
    }
    transaction.commit().map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    validate_source_tip(source_repository, &session.source_branch, head)?;
    require_clean_source(source_repository)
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

fn commit_cherry_pick(
    repository: &Repository,
    source_commit: &Commit<'_>,
    message: &str,
) -> Result<Oid, Error> {
    let mut index =
        repository.index().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    let tree_oid =
        index.write_tree().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    let tree = repository
        .find_tree(tree_oid)
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    let parent = repository
        .head()
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?
        .peel_to_commit()
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    repository
        .commit(
            None,
            &source_commit.author(),
            &source_commit.committer(),
            message,
            &tree,
            &[&parent],
        )
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))
}

fn amend_cherry_pick(
    repository: &Repository,
    source_commit: &Commit<'_>,
    action: RebaseAction,
) -> Result<Oid, Error> {
    let mut index = repository.index().map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let tree_oid = index.write_tree().map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let tree =
        repository.find_tree(tree_oid).map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let head = repository
        .head()
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?
        .peel_to_commit()
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let message = match action {
        RebaseAction::Squash => {
            let previous = commit_message(&head, REBASE_AMEND_STEP)?;
            let source = commit_message(source_commit, REBASE_AMEND_STEP)?;
            format!("{previous}{SQUASH_MESSAGE_SEPARATOR}{source}")
        }
        RebaseAction::Fixup => commit_message(&head, REBASE_AMEND_STEP)?.to_string(),
        RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit | RebaseAction::Drop => {
            return Err(rebase_error(REBASE_AMEND_STEP, SQUASH_POSITION_DETAIL));
        }
    };
    head.amend(None, None, None, None, Some(&message), Some(&tree))
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))
}

fn parse_oid(value: &str) -> Result<Oid, Error> {
    validated_oid(value)
}

fn validate_step_message(step: &RebaseStep) -> Result<(), Error> {
    if let Some(message) = step.message.as_deref() {
        if message.contains('\0') {
            return Err(Error::Validation {
                reason: "rebase message must not contain NUL".to_string(),
            });
        }
    }
    match step.action {
        RebaseAction::Reword => {
            let message = step
                .message
                .as_deref()
                .ok_or_else(|| rebase_error(REBASE_PARSE_STEP, REWORD_MESSAGE_DETAIL))?;
            if message.is_empty() {
                return Err(rebase_error(REBASE_PARSE_STEP, REWORD_MESSAGE_DETAIL));
            }
        }
        RebaseAction::Pick
        | RebaseAction::Edit
        | RebaseAction::Squash
        | RebaseAction::Fixup
        | RebaseAction::Drop => {
            if step.message.is_some() {
                return Err(rebase_error(REBASE_PARSE_STEP, UNEXPECTED_MESSAGE_DETAIL));
            }
        }
    }
    Ok(())
}

fn requires_source_message(action: RebaseAction) -> bool {
    matches!(action, RebaseAction::Pick | RebaseAction::Edit | RebaseAction::Squash)
}

fn step_message<'a>(step: &'a RebaseStep, source_commit: &'a Commit<'_>) -> Result<&'a str, Error> {
    match step.action {
        RebaseAction::Reword => step
            .message
            .as_deref()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, REWORD_MESSAGE_DETAIL)),
        RebaseAction::Pick | RebaseAction::Edit => {
            commit_message(source_commit, REBASE_EXECUTE_STEP)
        }
        RebaseAction::Squash | RebaseAction::Fixup | RebaseAction::Drop => {
            Err(rebase_error(REBASE_EXECUTE_STEP, SQUASH_POSITION_DETAIL))
        }
    }
}

fn commit_message<'a>(commit: &'a Commit<'_>, operation: &'static str) -> Result<&'a str, Error> {
    commit.message().ok_or_else(|| rebase_error(operation, COMMIT_MESSAGE_DETAIL))
}

fn rebase_git_error(operation: &'static str, error: git2::Error) -> Error {
    rebase_error(operation, error.message().to_string())
}

fn rebase_error(operation: &'static str, detail: impl Into<String>) -> Error {
    Error::Rebase { step: operation.to_string(), detail: detail.into() }
}
