use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
};

use git2::{Commit, Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{RebaseAction, RebaseExecution, RebasePause, RebasePlan, RebaseStep};
use tempfile::TempDir;

use crate::repository::open_repository;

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
const MERGE_ACTION_DETAIL: &str = "merge commits must use the drop action";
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
    is_merge: bool,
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
    Paused {
        sequencer_head_oid: String,
        applied_step_count: u32,
        edit_commit_oid: String,
        next_step_index: usize,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RebaseSession {
    source_git_dir: PathBuf,
    plan: RebasePlan,
    next_step_index: usize,
    applied_step_count: u32,
    edit_commit_oid: String,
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
    let upstream = parse_oid(upstream_oid, REBASE_BUILD_STEP)?;
    let head = parse_oid(head_oid, REBASE_BUILD_STEP)?;
    let range = commit_range(&repository, upstream, head, REBASE_BUILD_STEP)?;
    let steps = range
        .into_iter()
        .map(|commit| RebaseStep {
            action: if commit.is_merge { RebaseAction::Drop } else { RebaseAction::Pick },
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
    let source_repository = open_repository(repo_path)?;
    let upstream = validate_rebase_plan(&source_repository, &plan)?;
    let sequencer = SequencerRepository::new(&source_repository, upstream)?;
    match replay_plan(&sequencer.repository, &plan, 0, INITIAL_APPLIED_STEP_COUNT) {
        Ok(ReplayResult::Completed(execution)) => {
            persist_rebase_result(
                &source_repository,
                &sequencer.repository,
                parse_oid(&execution.sequencer_head_oid, REBASE_EXECUTE_STEP)?,
            )?;
            Ok(execution)
        }
        Ok(ReplayResult::Paused {
            sequencer_head_oid,
            applied_step_count,
            edit_commit_oid,
            next_step_index,
        }) => {
            let pause_next_step_index = rebase_step_index(next_step_index)?;
            let session = RebaseSession {
                source_git_dir: canonical_repository_path(&source_repository)?,
                plan,
                next_step_index,
                applied_step_count,
                edit_commit_oid: edit_commit_oid.clone(),
            };
            write_rebase_session(&sequencer.repository, &session)?;
            let sequencer_path = sequencer.retain_for_pause()?;
            Ok(RebaseExecution {
                sequencer_head_oid,
                applied_step_count,
                pause: Some(RebasePause {
                    sequencer_path: path_to_string(&sequencer_path)?,
                    edit_commit_oid,
                    next_step_index: pause_next_step_index,
                }),
            })
        }
        Err(ReplayFailure::Conflict { commit_oid, paths }) => {
            let sequencer_path = sequencer.retain_for_conflict();
            Err(Error::RebaseConflict { commit_oid, paths, sequencer_path })
        }
        Err(ReplayFailure::Error(error)) => Err(error),
    }
}

pub fn continue_rebase_plan(repo_path: &str, pause: RebasePause) -> Result<RebaseExecution, Error> {
    let source_repository = open_repository(repo_path)?;
    let sequencer_path = validate_sequencer_path(&pause.sequencer_path)?;
    let sequencer_repository = open_repository(path_to_str(&sequencer_path)?)?;
    let session = read_rebase_session(&sequencer_repository)?;
    validate_rebase_session(&source_repository, &pause, &session)?;

    amend_edit_commit(&sequencer_repository)?;
    match replay_plan(
        &sequencer_repository,
        &session.plan,
        session.next_step_index,
        session.applied_step_count,
    ) {
        Ok(ReplayResult::Completed(execution)) => {
            persist_rebase_result(
                &source_repository,
                &sequencer_repository,
                parse_oid(&execution.sequencer_head_oid, REBASE_EXECUTE_STEP)?,
            )?;
            drop(sequencer_repository);
            std::fs::remove_dir_all(&sequencer_path)
                .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
            Ok(execution)
        }
        Ok(ReplayResult::Paused {
            sequencer_head_oid,
            applied_step_count,
            edit_commit_oid,
            next_step_index,
        }) => {
            let pause_next_step_index = rebase_step_index(next_step_index)?;
            let next_session = RebaseSession {
                source_git_dir: canonical_repository_path(&source_repository)?,
                plan: session.plan,
                next_step_index,
                applied_step_count,
                edit_commit_oid: edit_commit_oid.clone(),
            };
            write_rebase_session(&sequencer_repository, &next_session)?;
            Ok(RebaseExecution {
                sequencer_head_oid,
                applied_step_count,
                pause: Some(RebasePause {
                    sequencer_path: path_to_string(&sequencer_path)?,
                    edit_commit_oid,
                    next_step_index: pause_next_step_index,
                }),
            })
        }
        Err(ReplayFailure::Conflict { commit_oid, paths }) => {
            Err(Error::RebaseConflict { commit_oid, paths, sequencer_path })
        }
        Err(ReplayFailure::Error(error)) => Err(error),
    }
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

    fn retain_for_conflict(self) -> PathBuf {
        let Self { repository, directory } = self;
        drop(repository);
        directory.keep()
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

    let upstream = parse_oid(&plan.upstream_oid, REBASE_PARSE_STEP)?;
    let head = parse_oid(&plan.head_oid, REBASE_PARSE_STEP)?;
    let range = commit_range(repository, upstream, head, REBASE_PARSE_STEP)?;
    let positions: HashMap<Oid, usize> =
        range.iter().enumerate().map(|(position, commit)| (commit.oid, position)).collect();
    let mut seen_oids = HashSet::new();
    let mut applied_commit_count = NO_APPLIED_COMMITS;
    for step in &plan.steps {
        let oid = parse_oid(&step.commit_oid, REBASE_PARSE_STEP)?;
        let source_position = match positions.get(&oid) {
            Some(position) => position,
            None => return Err(Error::RebasePlanCommitOutsideRange { oid: oid.to_string() }),
        };
        if !seen_oids.insert(oid) {
            return Err(Error::RebasePlanDuplicateCommit { oid: oid.to_string() });
        }

        let source_commit = range
            .get(*source_position)
            .ok_or_else(|| Error::RebasePlanCommitOutsideRange { oid: oid.to_string() })?;
        if source_commit.is_merge && step.action != RebaseAction::Drop {
            return Err(rebase_error(REBASE_PARSE_STEP, MERGE_ACTION_DETAIL));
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

    validate_merge_order(&range, &plan.steps)?;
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
        range.push(RangeCommit { oid, is_merge: commit.parent_count() > MERGE_PARENT_THRESHOLD });
    }
    if range.is_empty() {
        return Err(rebase_error(operation, EMPTY_RANGE_DETAIL));
    }
    Ok(range)
}

fn validate_merge_order(range: &[RangeCommit], steps: &[RebaseStep]) -> Result<(), Error> {
    let plan_positions: HashMap<Oid, usize> = steps
        .iter()
        .enumerate()
        .map(|(position, step)| {
            let oid = parse_oid(&step.commit_oid, REBASE_PARSE_STEP)?;
            Ok((oid, position))
        })
        .collect::<Result<_, Error>>()?;

    for (merge_position, commit) in range.iter().enumerate() {
        if !commit.is_merge {
            continue;
        }
        let before_positions = range
            .iter()
            .take(merge_position + NEXT_RANGE_POSITION)
            .map(|candidate| {
                plan_positions.get(&candidate.oid).copied().ok_or_else(|| {
                    Error::RebasePlanMissingCommit { oid: candidate.oid.to_string() }
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let after_positions = range
            .iter()
            .skip(merge_position + NEXT_RANGE_POSITION)
            .map(|candidate| {
                plan_positions.get(&candidate.oid).copied().ok_or_else(|| {
                    Error::RebasePlanMissingCommit { oid: candidate.oid.to_string() }
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let latest_before = before_positions
            .into_iter()
            .max()
            .ok_or_else(|| Error::RebasePlanMissingCommit { oid: commit.oid.to_string() })?;
        let earliest_after = after_positions.into_iter().min();
        if let Some(earliest_after) = earliest_after {
            if latest_before > earliest_after {
                return Err(Error::RebasePlanIllegalReorder { merge_oid: commit.oid.to_string() });
            }
        }
    }
    Ok(())
}

fn replay_plan(
    repository: &Repository,
    plan: &RebasePlan,
    start_step_index: usize,
    mut applied_step_count: u32,
) -> Result<ReplayResult, ReplayFailure> {
    for (step_index, step) in plan.steps.iter().enumerate().skip(start_step_index) {
        if step.action == RebaseAction::Drop {
            continue;
        }
        let oid = parse_oid(&step.commit_oid, REBASE_EXECUTE_STEP)?;
        let source_commit = repository
            .find_commit(oid)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        repository
            .cherrypick(&source_commit, None)
            .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        let index =
            repository.index().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        if index.has_conflicts() {
            return Err(ReplayFailure::Conflict {
                commit_oid: oid.to_string(),
                paths: conflict_paths(&index)?,
            });
        }

        match step.action {
            RebaseAction::Pick | RebaseAction::Reword => {
                let message = step_message(step, &source_commit)?;
                commit_cherry_pick(repository, &source_commit, message)?;
            }
            RebaseAction::Edit => {
                let message = step_message(step, &source_commit)?;
                commit_cherry_pick(repository, &source_commit, message)?;
            }
            RebaseAction::Squash | RebaseAction::Fixup => {
                amend_cherry_pick(repository, &source_commit, step.action)?;
            }
            RebaseAction::Drop => {}
        }
        repository.cleanup_state().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        applied_step_count = applied_step_count
            .checked_add(1)
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, APPLIED_STEP_COUNT_DETAIL))?;
        if step.action == RebaseAction::Edit {
            let head = repository
                .head()
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
                .peel_to_commit()
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
            let next_step_index = step_index
                .checked_add(NEXT_RANGE_POSITION)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, APPLIED_STEP_COUNT_DETAIL))?;
            return Ok(ReplayResult::Paused {
                sequencer_head_oid: head.id().to_string(),
                applied_step_count,
                edit_commit_oid: oid.to_string(),
                next_step_index,
            });
        }
    }

    let head = repository
        .head()
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
        .peel_to_commit()
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    Ok(ReplayResult::Completed(RebaseExecution {
        sequencer_head_oid: head.id().to_string(),
        applied_step_count,
        pause: None,
    }))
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
    std::fs::write(rebase_session_path(repository), state)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn read_rebase_session(repository: &Repository) -> Result<RebaseSession, Error> {
    let state = std::fs::read(rebase_session_path(repository))
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    serde_json::from_slice(&state).map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn validate_rebase_session(
    source_repository: &Repository,
    pause: &RebasePause,
    session: &RebaseSession,
) -> Result<(), Error> {
    if canonical_repository_path(source_repository)? != session.source_git_dir {
        return Err(rebase_error(
            REBASE_EXECUTE_STEP,
            "rebase session belongs to another repository",
        ));
    }
    let next_step_index = usize::try_from(pause.next_step_index)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if next_step_index != session.next_step_index
        || pause.edit_commit_oid != session.edit_commit_oid
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, "rebase pause does not match its session"));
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
    let path = Path::new(value)
        .canonicalize()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    let temp_directory = std::env::temp_dir()
        .canonicalize()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    let valid_prefix = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(SEQUENCER_DIRECTORY_PREFIX));
    if !path.starts_with(&temp_directory) || !valid_prefix {
        return Err(rebase_error(REBASE_EXECUTE_STEP, "invalid rebase sequencer path"));
    }
    Ok(path)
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

fn persist_rebase_result(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    head: Oid,
) -> Result<(), Error> {
    let source_objects =
        source_repository.odb().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    let sequencer_objects =
        sequencer_repository.odb().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    persist_commit(&source_objects, &sequencer_objects, sequencer_repository, head)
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
) -> Result<(), Error> {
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
            Some(DETACHED_HEAD_REF),
            &source_commit.author(),
            &source_commit.committer(),
            message,
            &tree,
            &[&parent],
        )
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    Ok(())
}

fn amend_cherry_pick(
    repository: &Repository,
    source_commit: &Commit<'_>,
    action: RebaseAction,
) -> Result<(), Error> {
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
    head.amend(Some(DETACHED_HEAD_REF), None, None, None, Some(&message), Some(&tree))
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    Ok(())
}

fn parse_oid(value: &str, operation: &'static str) -> Result<Oid, Error> {
    Oid::from_str(value).map_err(|err| rebase_git_error(operation, err))
}

fn validate_step_message(step: &RebaseStep) -> Result<(), Error> {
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
