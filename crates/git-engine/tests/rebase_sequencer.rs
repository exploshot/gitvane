#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{
    fs,
    path::{Path, PathBuf},
    process,
};
use test_support::commit_staged_to;
use test_support::{configure_identity, signature, write_file};

use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{RebaseAction, RebasePause, RebasePlan};
const COMMITTER_NAME: &str = "Test Author";
const COMMITTER_EMAIL: &str = "author@example.test";
const EXPECTED_LINEAR_STEP_COUNT: usize = 4;
const EXPECTED_EXECUTED_STEP_COUNT: u32 = 4;
const EXPECTED_CONFLICT_PATH_COUNT: usize = 1;
const MINIMUM_CONFLICT_PATH_POPULATION: usize = 1;
const FIRST_STEP_POSITION: usize = 0;
const SECOND_STEP_POSITION: usize = 1;
const THIRD_STEP_POSITION: usize = 2;
const FOURTH_STEP_POSITION: usize = 3;
const MINIMUM_PLAN_POPULATION: usize = 1;
const SEQUENCER_DIRECTORY_PREFIX: &str = "ngg-rebase-sequencer-";
const SEQUENCER_ROOT_DIRECTORY: &str = "ngg-rebase-sequencers";
const PRIVATE_SEQUENCER_MARKER_FILE: &str = ".git/.ngg-rebase-sequencer";
const SEQUENCER_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v1";
const INVALID_SEQUENCER_DIRECTORY_DETAIL: &str = "the retained sequencer directory is invalid";
const EARLIER_LOCATION_DETAIL: &str =
    "earlier temporary session or different repository location requires explicit migration";
const REBASE_EXECUTE_STEP: &str = "execute_plan";
const WORKTREE_CONFIG_KEY: &str = "core.worktree";
const FIRST_CONTINUATION_STEP: u32 = 0;

struct Fixture {
    path: PathBuf,
    repository: Repository,
    base: Oid,
    first: Oid,
    head: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-rebase-{name}-{}", process::id()));
    path
}

fn commit(repository: &Repository, message: &str, parent: Option<Oid>) -> Oid {
    test_support::stage(repository, "file.txt");
    let signature = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    let parents: Vec<_> = parent.into_iter().collect();
    commit_staged_to(repository, Some("HEAD"), &parents, message, &signature)
}

fn linear_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("fixture directory must be creatable");
    let repository = Repository::init(&path).expect("fixture repository must initialize");
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);

    write_file(&path, "file.txt", "base\n");
    let base = commit(&repository, "base", None);
    write_file(&path, "file.txt", "topic\n");
    let first = commit(&repository, "first", Some(base));
    write_file(&path, "file.txt", "upstream\n");
    let second = commit(&repository, "second", Some(first));
    write_file(&path, "file.txt", "third\n");
    let third = commit(&repository, "third", Some(second));
    write_file(&path, "file.txt", "fourth\n");
    let head = commit(&repository, "fourth", Some(third));

    Fixture { path, repository, base, first, head }
}

fn fixture_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("fixture path must be valid utf-8")
}

fn assert_plan_population(plan: &RebasePlan) {
    let population = plan.steps.len();
    assert!(
        population >= MINIMUM_PLAN_POPULATION,
        "expected a non-empty rebase plan, got {population} steps"
    );
    let attributed =
        plan.steps.iter().filter(|step| step.author.is_some() && step.timestamp.is_some());
    assert_eq!(attributed.count(), population);
}

fn blob_contents(repository: &Repository, commit_oid: Oid, path: &str) -> Vec<u8> {
    let commit = repository.find_commit(commit_oid).expect("commit must exist");
    let tree = commit.tree().expect("commit tree must exist");
    let entry = tree.get_name(path).expect("tree entry must exist");
    repository.find_blob(entry.id()).expect("tree entry must be a blob").content().to_vec()
}

fn sequencer_root_path(fixture: &Fixture) -> PathBuf {
    fixture
        .repository
        .path()
        .canonicalize()
        .expect("fixture git directory must canonicalize")
        .join(SEQUENCER_ROOT_DIRECTORY)
}

fn created_sequencer_root(fixture: &Fixture) -> PathBuf {
    let root = sequencer_root_path(fixture);
    fs::create_dir_all(&root).expect("sequencer root must be creatable");
    root
}

fn sequencer_path_in(root: &Path, name: &str) -> PathBuf {
    root.join(format!("{SEQUENCER_DIRECTORY_PREFIX}{name}"))
}

fn write_sequencer_marker(path: &Path, contents: &str) {
    fs::write(path.join(PRIVATE_SEQUENCER_MARKER_FILE), contents)
        .expect("sequencer marker must be writable");
}

fn initialize_sequencer_repository(path: &Path) {
    Repository::init(path).expect("sequencer repository must initialize");
    write_sequencer_marker(path, SEQUENCER_MARKER_CONTENT);
}

fn created_sequencer_repository(root: &Path, name: &str) -> PathBuf {
    let path = sequencer_path_in(root, name);
    fs::create_dir(&path).expect("sequencer directory must be creatable");
    initialize_sequencer_repository(&path);
    path
}

fn pause_for(sequencer_path: &Path) -> RebasePause {
    RebasePause {
        sequencer_path: sequencer_path.to_string_lossy().into_owned(),
        edit_commit_oid: String::new(),
        next_step_index: FIRST_CONTINUATION_STEP,
    }
}

fn assert_session_cleanup_rejected(
    fixture: &Fixture,
    input: &Path,
    target: &Path,
    expected_detail: &str,
) {
    let error = git_engine::cleanup_rebase_session(
        fixture_path(fixture),
        pause_for(input),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("invalid retained sequencer path must be rejected");
    match error {
        Error::Rebase { step, detail, .. } => {
            assert_eq!(step, REBASE_EXECUTE_STEP, "unexpected rejecting rebase step");
            assert!(detail.contains(expected_detail), "unexpected rejection detail: {detail}");
        }
        other => panic!("expected sequencer validation rejection, got {other:?}"),
    }
    assert!(target.exists(), "rejected cleanup must preserve the target directory");
}

fn sequencer_recoveries(
    repo_path: &str,
) -> Result<Vec<shared_types::RebaseRecovery>, shared_errors::Error> {
    let listing = git_engine::list_rebase_recoveries(repo_path)?;
    Ok(listing
        .entries
        .into_iter()
        .filter_map(|entry| match entry {
            shared_types::RebaseRecoveryEntry::Available(recovery) => Some(recovery),
            shared_types::RebaseRecoveryEntry::Unavailable(_) => None,
        })
        .collect())
}

#[test]
fn execute_rebase_plan_persists_squash_fixup_and_reword_results() {
    let fixture = linear_fixture("execute-plan");
    let mut plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .expect("rebase plan must build");
    assert_plan_population(&plan);
    assert_eq!(plan.steps.len(), EXPECTED_LINEAR_STEP_COUNT, "unexpected rebase plan length");
    plan.steps[SECOND_STEP_POSITION].action = RebaseAction::Squash;
    plan.steps[THIRD_STEP_POSITION].action = RebaseAction::Fixup;
    plan.steps[FOURTH_STEP_POSITION].action = RebaseAction::Reword;
    plan.steps[FOURTH_STEP_POSITION].message = Some("rewritten fourth".to_string());

    let execution = git_engine::execute_rebase_plan(
        fixture_path(&fixture),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("durable rebase execution must succeed");
    assert_eq!(execution.applied_step_count, EXPECTED_EXECUTED_STEP_COUNT);
    assert_ne!(execution.sequencer_head_oid, fixture.head.to_string());
    let durable_oid =
        Oid::from_str(&execution.sequencer_head_oid).expect("returned durable oid must be valid");
    let freshly_opened = Repository::open(fixture_path(&fixture))
        .expect("source repository must reopen after execution");
    freshly_opened
        .find_commit(durable_oid)
        .expect("returned durable oid must resolve in a fresh source repository");
    assert_eq!(
        fixture.repository.head().expect("fixture head must remain readable").target(),
        Some(durable_oid),
        "completed execution must move the source checkout head"
    );
}

#[test]
fn execute_rebase_plan_pauses_for_edit_then_continues_from_its_durable_session() {
    let fixture = linear_fixture("edit-pause");
    let source_head = fixture.repository.head().expect("fixture head must exist").target();
    let mut plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .expect("edit plan must build");
    let edit_commit_oid = plan.steps[FIRST_STEP_POSITION].commit_oid.clone();
    plan.steps[FIRST_STEP_POSITION].action = RebaseAction::Edit;

    let paused = git_engine::execute_rebase_plan(
        fixture_path(&fixture),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("edit action must pause the rebase");
    assert_eq!(paused.applied_step_count, 1, "only the edit step may be applied before pause");
    let pause = paused.pause.expect("edit action must return a continuation pause");
    assert_eq!(pause.edit_commit_oid, edit_commit_oid, "pause must identify the edited commit");
    assert_eq!(pause.next_step_index, 1, "continuation must start after the edit step");
    assert!(
        Path::new(&pause.sequencer_path).is_dir(),
        "pause must retain an editable sequencer repository"
    );
    assert_eq!(
        fixture.repository.head().expect("source head must remain readable").target(),
        source_head,
        "pausing must not move the source checkout head"
    );

    let sequencer =
        Repository::open(&pause.sequencer_path).expect("sequencer must remain openable");
    let sequencer_workdir = sequencer.workdir().expect("sequencer must have a workdir");
    write_file(sequencer_workdir, "edited.txt", "amended during edit pause\n");
    test_support::stage(&sequencer, "edited.txt");

    let completed = git_engine::continue_rebase_plan(
        fixture_path(&fixture),
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continuation must replay the remaining steps");
    assert!(completed.pause.is_none(), "completed continuation must not retain a pause");
    assert_eq!(
        completed.applied_step_count, EXPECTED_EXECUTED_STEP_COUNT,
        "continuation must apply every non-drop step"
    );
    assert!(
        !Path::new(&pause.sequencer_path).exists(),
        "completed continuation must remove its temporary sequencer repository"
    );
    let durable_oid = Oid::from_str(&completed.sequencer_head_oid)
        .expect("completed sequencer head must be a valid oid");
    let source = Repository::open(fixture_path(&fixture)).expect("source repository must reopen");
    assert_eq!(
        blob_contents(&source, durable_oid, "edited.txt"),
        b"amended during edit pause\n",
        "continuation must persist the amended edit commit into the source object database"
    );
}

fn exec_isolation_upstream(repository: &Repository, base: Oid, content: &str) -> Oid {
    let parent = repository.find_commit(base).expect("base commit");
    let mut builder =
        repository.treebuilder(Some(&parent.tree().expect("base tree"))).expect("treebuilder");
    let blob = repository.blob(content.as_bytes()).expect("blob");
    builder.insert("file.txt", blob, git2::FileMode::Blob.into()).expect("insert blob");
    let tree = repository.find_tree(builder.write().expect("write tree")).expect("find tree");
    let signature = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    repository
        .commit(None, &signature, &signature, "upstream", &tree, &[&parent])
        .expect("upstream commit")
}

// The exec environment feature (H4, NGG-4248) lives only in the native
// rebase engine (crates/git-engine/src/sequencer/rebase.rs), which runs
// directly against the caller's own repository and workdir; it has no
// separate retained sequencer worktree.
#[test]
fn rebase_exec_runs_with_no_repository_location_and_cannot_reach_the_outer_repository() {
    let (_directory, repository) = test_support::repository();
    configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
    let path = repository.workdir().expect("workdir").to_str().expect("utf8 path").to_owned();

    test_support::write_and_stage(&repository, "file.txt", "base\n");
    let base = commit(&repository, "base", None);
    test_support::write_and_stage(&repository, "file.txt", "topic\n");
    let topic1 = commit(&repository, "topic1", Some(base));
    test_support::write_and_stage(&repository, "other.txt", "topic2\n");
    let topic2 = test_support::commit_staged_to(
        &repository,
        Some("HEAD"),
        &[topic1],
        "topic2",
        &signature(COMMITTER_NAME, COMMITTER_EMAIL),
    );
    let upstream = exec_isolation_upstream(&repository, base, "upstream\n");

    let result = git_engine::run_native_rebase(
        &path,
        &upstream.to_string(),
        &topic2.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    );
    let Err(Error::RebaseConflict { sequencer_path, .. }) = result else {
        panic!("expected a paused rebase conflict: {result:?}");
    };
    let outer_git_dir = repository.path().to_path_buf();
    assert_eq!(sequencer_path, repository.workdir().expect("workdir"));

    let paused = Repository::open(&path).expect("repository with the index of the paused rebase");
    test_support::write_and_stage(&paused, "file.txt", "resolved\n");
    let check_directory = scratch_repo_path("exec-isolation-check");
    fs::create_dir_all(&check_directory).expect("check directory must be creatable");

    let todo_path = repository.path().join("rebase-merge").join("git-rebase-todo");
    let remaining = fs::read_to_string(&todo_path).expect("todo file must exist while paused");
    let exec_line = format!(
        "exec mkdir -p nested && (cd nested && git init -q && git rev-parse --absolute-git-dir) > {check}/gitdir.txt && pwd > {check}/cwd.txt && printf 'GIT_DIR=%s\\nGIT_WORK_TREE=%s\\nGIT_INDEX_FILE=%s\\n' \"${{GIT_DIR-unset}}\" \"${{GIT_WORK_TREE-unset}}\" \"${{GIT_INDEX_FILE-unset}}\" > {check}/env.txt\n",
        check = check_directory.display()
    );
    fs::write(&todo_path, format!("{exec_line}{remaining}"))
        .expect("todo file must accept the injected exec step");

    git_engine::continue_native_rebase(
        &path,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .expect("continuation must run the injected exec step and the remaining pick");

    let cwd = fs::read_to_string(check_directory.join("cwd.txt")).expect("cwd must be captured");
    assert_eq!(
        cwd.trim(),
        repository.workdir().expect("workdir").to_str().expect("utf8 workdir"),
        "exec must run with its cwd at the top of the repository workdir"
    );
    let env = fs::read_to_string(check_directory.join("env.txt")).expect("env must be captured");
    for unset_line in ["GIT_DIR=unset", "GIT_WORK_TREE=unset", "GIT_INDEX_FILE=unset"] {
        assert!(env.contains(unset_line), "exec must not see {unset_line}: {env}");
    }
    let gitdir =
        fs::read_to_string(check_directory.join("gitdir.txt")).expect("gitdir must be captured");
    let nested_git_dir =
        fs::canonicalize(repository.workdir().expect("workdir").join("nested").join(".git"))
            .expect("the exec's git init must have created its own nested repository");
    assert_eq!(
        fs::canonicalize(gitdir.trim()).expect("captured git dir must resolve"),
        nested_git_dir,
        "exec's git init must target its own nested repository"
    );
    assert_ne!(
        nested_git_dir,
        fs::canonicalize(&outer_git_dir).expect("outer git dir must resolve"),
        "exec's git init must never resolve to the outer repository"
    );

    let _ = fs::remove_dir_all(&check_directory);
}

#[test]
fn execute_rebase_plan_retains_a_conflict_sequencer_until_explicit_cleanup() {
    let fixture = linear_fixture("conflict-state");
    let mut plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .expect("conflict plan must build");
    assert_plan_population(&plan);
    let topic_step = plan.steps.remove(FIRST_STEP_POSITION);
    let upstream_step = plan.steps.remove(FIRST_STEP_POSITION);
    let conflicting_oid = upstream_step.commit_oid.clone();
    plan.steps.insert(FIRST_STEP_POSITION, upstream_step);
    plan.steps.insert(SECOND_STEP_POSITION, topic_step);

    let error = git_engine::execute_rebase_plan(
        fixture_path(&fixture),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("reordered conflicting commit must report conflict state");
    match error {
        Error::RebaseConflict { commit_oid, paths, sequencer_path } => {
            assert_eq!(commit_oid, conflicting_oid, "conflict must identify the applied commit");
            let conflict_path_count = paths.len();
            assert!(
                conflict_path_count >= MINIMUM_CONFLICT_PATH_POPULATION,
                "expected a populated conflict path set, got {conflict_path_count} paths"
            );
            assert_eq!(
                conflict_path_count, EXPECTED_CONFLICT_PATH_COUNT,
                "unexpected conflicting path count"
            );
            assert!(paths.iter().any(|path| path == "file.txt"));
            let sequencer_repository = Repository::open(&sequencer_path)
                .expect("retained sequencer repository must remain inspectable");
            let sequencer_index = sequencer_repository
                .index()
                .expect("retained sequencer index must remain inspectable");
            assert!(
                sequencer_index.has_conflicts(),
                "retained sequencer index must report conflicts"
            );
            let recoveries = sequencer_recoveries(fixture_path(&fixture))
                .expect("conflict recovery must be discoverable");
            let pause = recoveries[0].execution.pause.clone().expect("conflict pause must exist");
            drop(sequencer_index);
            drop(sequencer_repository);
            git_engine::cleanup_rebase_session(
                fixture_path(&fixture),
                pause,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("explicit source-bound cleanup must remove retained conflict");
            assert!(!sequencer_path.exists(), "explicitly cleaned sequencer must be gone");
            assert!(
                sequencer_recoveries(fixture_path(&fixture))
                    .expect("journal remains readable")
                    .is_empty()
            );
        }
        other => panic!("expected durable rebase conflict, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn cleanup_rebase_session_rejects_a_sequencer_symlink_to_an_external_target() {
    let fixture = linear_fixture("cleanup-symlink");
    let root = created_sequencer_root(&fixture);
    let external = tempfile::tempdir().expect("external directory must be creatable");
    initialize_sequencer_repository(external.path());
    let input = sequencer_path_in(&root, "symlink");
    symlink(external.path(), &input).expect("sequencer symlink must be creatable");

    assert_session_cleanup_rejected(
        &fixture,
        &input,
        external.path(),
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
}

#[test]
fn cleanup_rebase_session_rejects_a_prefixed_directory_without_a_marker() {
    let fixture = linear_fixture("cleanup-no-marker");
    let root = created_sequencer_root(&fixture);
    let sequencer = sequencer_path_in(&root, "no-marker");
    fs::create_dir(&sequencer).expect("sequencer directory must be creatable");
    Repository::init(&sequencer).expect("sequencer repository must initialize");

    assert_session_cleanup_rejected(
        &fixture,
        &sequencer,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
}

#[test]
fn cleanup_rebase_session_rejects_an_absolute_parent_traversal_path() {
    let fixture = linear_fixture("cleanup-absolute-traversal");
    let root = created_sequencer_root(&fixture);
    let sequencer = created_sequencer_repository(&root, "absolute-traversal");
    let sibling = root.join("sibling");
    fs::create_dir(&sibling).expect("sibling directory must be creatable");
    let sequencer_name = sequencer.file_name().expect("sequencer directory must have a name");
    let input = sibling.join("..").join(sequencer_name);

    assert_session_cleanup_rejected(&fixture, &input, &sequencer, EARLIER_LOCATION_DETAIL);
}

#[test]
fn cleanup_rebase_session_rejects_a_sequencer_whose_workdir_points_elsewhere() {
    let fixture = linear_fixture("cleanup-redirected-workdir");
    let root = created_sequencer_root(&fixture);
    let external = tempfile::tempdir().expect("external workdir must be creatable");
    let sequencer = created_sequencer_repository(&root, "redirected-workdir");
    let repository = Repository::open(&sequencer).expect("sequencer repository must reopen");
    repository
        .config()
        .expect("sequencer config must be readable")
        .set_str(
            WORKTREE_CONFIG_KEY,
            external.path().to_str().expect("external workdir path must be UTF-8"),
        )
        .expect("sequencer worktree redirection must be writable");
    drop(repository);

    assert_session_cleanup_rejected(
        &fixture,
        &sequencer,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
    assert!(external.path().is_dir(), "rejected cleanup must preserve the redirected workdir");
}

#[test]
fn build_rebase_plan_rejects_unsupported_merge_semantics() {
    let fixture = linear_fixture("merge-rejection");
    let first = fixture.repository.find_commit(fixture.first).unwrap();
    let main = fixture.repository.find_commit(fixture.head).unwrap();
    let signature = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    let side = fixture
        .repository
        .commit(None, &signature, &signature, "side", &first.tree().unwrap(), &[&first])
        .unwrap();
    let side = fixture.repository.find_commit(side).unwrap();
    let merge = fixture
        .repository
        .commit(None, &signature, &signature, "merge", &main.tree().unwrap(), &[&main, &side])
        .unwrap();
    let error = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &merge.to_string(),
    )
    .expect_err("merge-containing ranges must be rejected explicitly");
    assert!(matches!(error, Error::RebaseRangeContainsMerge { merge_oid }
        if merge_oid == merge.to_string()));
    let mut plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .unwrap();
    assert_plan_population(&plan);
    plan.head_oid = merge.to_string();
    plan.steps.push(shared_types::RebaseStep {
        action: RebaseAction::Pick,
        commit_oid: side.id().to_string(),
        message: None,
        author: None,
        timestamp: None,
        offset_minutes: 0,
    });
    plan.steps.push(shared_types::RebaseStep {
        action: RebaseAction::Drop,
        commit_oid: merge.to_string(),
        message: None,
        author: None,
        timestamp: None,
        offset_minutes: 0,
    });
    let error = git_engine::parse_rebase_plan(fixture_path(&fixture), plan).unwrap_err();
    assert!(matches!(error, Error::RebaseRangeContainsMerge { merge_oid }
        if merge_oid == merge.to_string()));
}

#[test]
fn parse_rebase_plan_rejects_specific_invalid_plan_variants() {
    let fixture = linear_fixture("validate-plan");
    let plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .expect("rebase plan must build");
    assert_plan_population(&plan);

    let empty = RebasePlan {
        upstream_oid: fixture.base.to_string(),
        head_oid: fixture.head.to_string(),
        steps: Vec::new(),
    };
    let empty_error = git_engine::parse_rebase_plan(fixture_path(&fixture), empty)
        .expect_err("empty plans must be rejected");
    assert!(matches!(&empty_error, Error::RebasePlanEmpty));

    let mut outside = plan.clone();
    outside.steps[FIRST_STEP_POSITION].commit_oid = fixture.base.to_string();
    let outside_error = git_engine::parse_rebase_plan(fixture_path(&fixture), outside)
        .expect_err("commits outside the range must be rejected");
    assert!(matches!(&outside_error, Error::RebasePlanCommitOutsideRange { .. }));

    let mut duplicate = plan.clone();
    duplicate.steps.push(plan.steps[FIRST_STEP_POSITION].clone());
    let duplicate_error = git_engine::parse_rebase_plan(fixture_path(&fixture), duplicate)
        .expect_err("duplicate oids must be rejected");
    assert!(matches!(&duplicate_error, Error::RebasePlanDuplicateCommit { .. }));

    let mut missing = plan;
    missing.steps.remove(THIRD_STEP_POSITION);
    let missing_error = git_engine::parse_rebase_plan(fixture_path(&fixture), missing)
        .expect_err("missing oids must be rejected");
    assert!(matches!(&missing_error, Error::RebasePlanMissingCommit { .. }));
}
