#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{
    fs,
    path::{Path, PathBuf},
    process,
};

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::{RebaseAction, RebasePause, RebasePlan};

const REBASE_SESSION_FILE: &str = "ngg-rebase-session.json";
const REFLOG_MESSAGE_FIELD: &str = "reflog_message";
const SOURCE_BRANCH_FIELD: &str = "source_branch";
const LEGACY_REBASE_REFLOG: &str = "rebase: apply sequencer result [NGG-50]";
const REBASE_FINISH_REFLOG: &str = "rebase (finish): apply sequencer result";
const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const COMMITTER_NAME: &str = "Test Author";
const COMMITTER_EMAIL: &str = "author@example.test";
const EXPECTED_LINEAR_STEP_COUNT: usize = 4;
const EXPECTED_EXECUTED_STEP_COUNT: u32 = 4;
const EXPECTED_CONFLICT_PATH_COUNT: usize = 1;
const MINIMUM_CONFLICT_PATH_POPULATION: usize = 1;
const EXPECTED_VALIDATION_REJECTION_CASE_COUNT: usize = 4;
const FIRST_STEP_POSITION: usize = 0;
const SECOND_STEP_POSITION: usize = 1;
const THIRD_STEP_POSITION: usize = 2;
const FOURTH_STEP_POSITION: usize = 3;
const MINIMUM_PLAN_POPULATION: usize = 1;
const SEQUENCER_DIRECTORY_PREFIX: &str = "ngg-rebase-sequencer-";
const SEQUENCER_ROOT_DIRECTORY: &str = "ngg-rebase-sequencers";
const PRIVATE_SEQUENCER_MARKER_FILE: &str = ".git/.ngg-rebase-sequencer";
const SEQUENCER_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v1";
const SHORT_MARKER_CONTENT: &str = "ngg";
const EQUAL_LENGTH_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v2";
const INVALID_SEQUENCER_DIRECTORY_DETAIL: &str = "the retained sequencer directory is invalid";
const INVALID_RECOVERY_DETAIL: &str = "invalid or unregistered rebase recovery journal entry";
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

fn signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn write_file(path: &Path, name: &str, contents: &str) {
    std::fs::write(path.join(name), contents).expect("fixture file must be writable");
}

fn stage_file(repository: &Repository, name: &str) {
    let mut index = repository.index().expect("fixture index must be readable");
    index.add_path(Path::new(name)).expect("fixture file must be stageable");
    index.write().expect("fixture index must be writable");
}

fn commit(repository: &Repository, message: &str, parent: Option<Oid>) -> Oid {
    stage_file(repository, "file.txt");
    let mut index = repository.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("fixture tree must be writable");
    let tree = repository.find_tree(tree_oid).expect("fixture tree must be findable");
    let signature = signature();
    let parent_commit = parent.map(|oid| repository.find_commit(oid).expect("parent must exist"));
    let parent_refs = parent_commit.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &parent_refs)
        .expect("fixture commit must succeed")
}

fn linear_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("fixture directory must be creatable");
    let repository = Repository::init(&path).expect("fixture repository must initialize");
    configure_committer(&repository);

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
    let error = git_engine::cleanup_rebase_session(fixture_path(fixture), pause_for(input))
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
fn build_rebase_plan_constructs_ordered_pick_steps() {
    let fixture = linear_fixture("build-plan");
    let plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .expect("rebase plan must build");

    assert_plan_population(&plan);
    assert_eq!(plan.steps.len(), EXPECTED_LINEAR_STEP_COUNT, "unexpected rebase plan length");
    assert!(
        plan.steps.iter().all(|step| step.action == RebaseAction::Pick),
        "linear fixture steps must all be pick actions"
    );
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

    let rejection_case_count = [
        matches!(&empty_error, Error::RebasePlanEmpty),
        matches!(&outside_error, Error::RebasePlanCommitOutsideRange { .. }),
        matches!(&duplicate_error, Error::RebasePlanDuplicateCommit { .. }),
        matches!(&missing_error, Error::RebasePlanMissingCommit { .. }),
    ]
    .into_iter()
    .filter(|accepted| *accepted)
    .count();
    assert_eq!(
        rejection_case_count, EXPECTED_VALIDATION_REJECTION_CASE_COUNT,
        "unexpected specific validation rejection count"
    );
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
    stage_file(&sequencer, "edited.txt");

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

#[test]
fn resumed_session_persisted_with_the_legacy_reflog_message_writes_the_current_message() {
    let fixture = linear_fixture("legacy-reflog-resume");
    let mut plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &fixture.head.to_string(),
    )
    .expect("edit plan must build");
    plan.steps[FIRST_STEP_POSITION].action = RebaseAction::Edit;
    let paused = git_engine::execute_rebase_plan(
        fixture_path(&fixture),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("edit action must pause the rebase");
    let pause = paused.pause.expect("edit action must return a continuation pause");
    let sequencer =
        Repository::open(&pause.sequencer_path).expect("sequencer must remain openable");
    let sequencer_workdir = sequencer.workdir().expect("sequencer must have a workdir");
    write_file(sequencer_workdir, "edited.txt", "amended during edit pause\n");
    stage_file(&sequencer, "edited.txt");
    let session_path = sequencer.path().join(REBASE_SESSION_FILE);
    let mut session: serde_json::Value =
        serde_json::from_slice(&fs::read(&session_path).expect("session file must exist"))
            .expect("session must be json");
    assert_eq!(session[REFLOG_MESSAGE_FIELD], REBASE_FINISH_REFLOG);
    session[REFLOG_MESSAGE_FIELD] = LEGACY_REBASE_REFLOG.into();
    let source_branch = session[SOURCE_BRANCH_FIELD]
        .as_str()
        .expect("session must name its source branch")
        .to_owned();
    fs::write(&session_path, serde_json::to_vec(&session).expect("session bytes"))
        .expect("legacy session must persist");
    drop(sequencer);

    git_engine::continue_rebase_plan(
        fixture_path(&fixture),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("legacy session must resume");

    let reflog = fixture.repository.reflog(&source_branch).expect("source branch reflog");
    let messages: Vec<String> = reflog
        .iter()
        .map(|entry| entry.message().expect("utf8 message").expect("message").to_owned())
        .collect();
    assert!(!messages.is_empty(), "reflog population");
    assert_eq!(messages[0], REBASE_FINISH_REFLOG, "{messages:?}");
    assert!(messages.iter().all(|message| message != LEGACY_REBASE_REFLOG), "{messages:?}");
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
            git_engine::cleanup_rebase_session(fixture_path(&fixture), pause)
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

#[test]
fn cleanup_rebase_session_rejects_a_directory_outside_the_sequencer_root() {
    let fixture = linear_fixture("cleanup-outside-root");
    created_sequencer_root(&fixture);
    let external = tempfile::tempdir().expect("external directory must be creatable");
    let sequencer = created_sequencer_repository(external.path(), "outside-root");

    assert_session_cleanup_rejected(&fixture, &sequencer, &sequencer, EARLIER_LOCATION_DETAIL);
}

#[test]
fn cleanup_rebase_session_rejects_a_nested_directory_under_the_sequencer_root() {
    let fixture = linear_fixture("cleanup-nested");
    let root = created_sequencer_root(&fixture);
    let nested_parent = root.join("nested");
    fs::create_dir(&nested_parent).expect("nested parent must be creatable");
    let sequencer = created_sequencer_repository(&nested_parent, "nested");

    assert_session_cleanup_rejected(&fixture, &sequencer, &sequencer, EARLIER_LOCATION_DETAIL);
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

#[cfg(unix)]
#[test]
fn cleanup_rebase_session_rejects_a_symlinked_sequencer_root() {
    let fixture = linear_fixture("cleanup-root-symlink");
    let root = sequencer_root_path(&fixture);
    let external = tempfile::tempdir().expect("external root must be creatable");
    let sequencer = created_sequencer_repository(external.path(), "root-symlink");
    symlink(external.path(), &root).expect("sequencer root symlink must be creatable");
    let input = sequencer_path_in(&root, "root-symlink");

    assert_session_cleanup_rejected(&fixture, &input, &sequencer, INVALID_RECOVERY_DETAIL);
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
fn cleanup_rebase_session_rejects_a_marker_of_wrong_length_or_wrong_content() {
    assert_eq!(
        EQUAL_LENGTH_MARKER_CONTENT.len(),
        SEQUENCER_MARKER_CONTENT.len(),
        "the content rejection case must not be decided by length"
    );
    assert_ne!(
        SHORT_MARKER_CONTENT.len(),
        SEQUENCER_MARKER_CONTENT.len(),
        "the length rejection case must differ in length"
    );
    let fixture = linear_fixture("cleanup-marker-content");
    let root = created_sequencer_root(&fixture);
    let sequencer = sequencer_path_in(&root, "marker-content");
    fs::create_dir(&sequencer).expect("sequencer directory must be creatable");
    Repository::init(&sequencer).expect("sequencer repository must initialize");

    write_sequencer_marker(&sequencer, SHORT_MARKER_CONTENT);
    assert_session_cleanup_rejected(
        &fixture,
        &sequencer,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );

    write_sequencer_marker(&sequencer, EQUAL_LENGTH_MARKER_CONTENT);
    assert_session_cleanup_rejected(
        &fixture,
        &sequencer,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
}

#[cfg(unix)]
#[test]
fn cleanup_rebase_session_rejects_a_marker_symlink() {
    let fixture = linear_fixture("cleanup-marker-symlink");
    let root = created_sequencer_root(&fixture);
    let external = tempfile::tempdir().expect("external directory must be creatable");
    let marker_target = external.path().join("marker");
    fs::write(&marker_target, SEQUENCER_MARKER_CONTENT)
        .expect("external marker target must be writable");
    let sequencer = created_sequencer_repository(&root, "marker-symlink");
    let marker_path = sequencer.join(PRIVATE_SEQUENCER_MARKER_FILE);
    fs::remove_file(&marker_path).expect("sequencer marker must be removable");
    symlink(&marker_target, &marker_path).expect("marker symlink must be creatable");

    assert_session_cleanup_rejected(
        &fixture,
        &sequencer,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
    assert!(marker_target.exists(), "rejected cleanup must preserve the marker target");
}

#[test]
fn cleanup_rebase_session_rejects_a_directory_with_a_substring_prefix() {
    let fixture = linear_fixture("cleanup-substring-prefix");
    let root = created_sequencer_root(&fixture);
    let sequencer = root.join(format!("retained-{SEQUENCER_DIRECTORY_PREFIX}case"));
    fs::create_dir(&sequencer).expect("sequencer directory must be creatable");
    initialize_sequencer_repository(&sequencer);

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
fn cleanup_rebase_session_rejects_a_relative_path_with_parent_traversal() {
    let fixture = linear_fixture("cleanup-relative-traversal");
    let root = created_sequencer_root(&fixture);
    let sequencer = created_sequencer_repository(&root, "relative-traversal");
    let input = Path::new(SEQUENCER_DIRECTORY_PREFIX).join("..");

    assert_session_cleanup_rejected(&fixture, &input, &sequencer, EARLIER_LOCATION_DETAIL);
}

#[test]
fn cleanup_rebase_session_rejects_a_path_containing_a_nul_byte() {
    let fixture = linear_fixture("cleanup-nul-byte");
    let root = created_sequencer_root(&fixture);
    let sequencer = created_sequencer_repository(&root, "nul-byte");
    let sequencer_path = sequencer.to_str().expect("sequencer directory path must be UTF-8");
    let input = PathBuf::from(format!("{sequencer_path}\0"));

    assert_session_cleanup_rejected(
        &fixture,
        &input,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
}

#[test]
fn cleanup_rebase_session_rejects_a_marked_non_repository() {
    let fixture = linear_fixture("cleanup-non-repository");
    let root = created_sequencer_root(&fixture);
    let sequencer = sequencer_path_in(&root, "non-repository");
    fs::create_dir_all(sequencer.join(".git")).expect("sequencer git directory must be creatable");
    write_sequencer_marker(&sequencer, SEQUENCER_MARKER_CONTENT);

    assert_session_cleanup_rejected(
        &fixture,
        &sequencer,
        &sequencer,
        INVALID_SEQUENCER_DIRECTORY_DETAIL,
    );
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
    let signature = signature();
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
fn rebase_availability_reports_merge_commits_in_range() {
    let fixture = linear_fixture("availability-merge");
    let first = fixture.repository.find_commit(fixture.first).unwrap();
    let main = fixture.repository.find_commit(fixture.head).unwrap();
    let signature = signature();
    let side = fixture
        .repository
        .commit(None, &signature, &signature, "side", &first.tree().unwrap(), &[&first])
        .unwrap();
    let side = fixture.repository.find_commit(side).unwrap();
    let merge = fixture
        .repository
        .commit(None, &signature, &signature, "merge", &main.tree().unwrap(), &[&main, &side])
        .unwrap();
    let base = fixture.base.to_string();
    let merge_oid = merge.to_string();

    let linear =
        git_engine::rebase_availability(fixture_path(&fixture), &base, &fixture.head.to_string())
            .unwrap();
    assert_eq!(linear, shared_types::RebaseAvailability::Available);

    let blocked =
        git_engine::rebase_availability(fixture_path(&fixture), &base, &merge_oid).unwrap();
    assert_eq!(
        blocked,
        shared_types::RebaseAvailability::BlockedByMergeCommit { merge_oid: merge_oid.clone() }
    );

    let above_merge =
        git_engine::rebase_availability(fixture_path(&fixture), &merge_oid, &merge_oid).unwrap();
    assert_eq!(above_merge, shared_types::RebaseAvailability::Available);

    let build_error =
        git_engine::build_rebase_plan(fixture_path(&fixture), &base, &merge_oid).unwrap_err();
    assert!(matches!(build_error, Error::RebaseRangeContainsMerge { merge_oid: reported }
        if reported == merge_oid));
}

fn configure_committer(repository: &Repository) {
    let mut config = repository.config().unwrap();
    config.set_str(USER_NAME_KEY, COMMITTER_NAME).unwrap();
    config.set_str(USER_EMAIL_KEY, COMMITTER_EMAIL).unwrap();
}
