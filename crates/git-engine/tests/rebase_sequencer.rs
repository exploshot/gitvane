use std::{
    path::{Path, PathBuf},
    process,
};

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::{RebaseAction, RebasePlan};

const EXPECTED_LINEAR_STEP_COUNT: usize = 4;
const EXPECTED_EXECUTED_STEP_COUNT: u32 = 4;
const EXPECTED_CONFLICT_PATH_COUNT: usize = 1;
const MINIMUM_CONFLICT_PATH_POPULATION: usize = 1;
const EXPECTED_VALIDATION_REJECTION_CASE_COUNT: usize = 4;
const EXPECTED_REORDER_REJECTION_CASE_COUNT: usize = 1;
const FIRST_STEP_POSITION: usize = 0;
const SECOND_STEP_POSITION: usize = 1;
const THIRD_STEP_POSITION: usize = 2;
const FOURTH_STEP_POSITION: usize = 3;
const NEXT_POSITION: usize = 1;
const MINIMUM_PLAN_POPULATION: usize = 1;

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
}

fn blob_contents(repository: &Repository, commit_oid: Oid, path: &str) -> Vec<u8> {
    let commit = repository.find_commit(commit_oid).expect("commit must exist");
    let tree = commit.tree().expect("commit tree must exist");
    let entry = tree.get_name(path).expect("tree entry must exist");
    repository.find_blob(entry.id()).expect("tree entry must be a blob").content().to_vec()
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
    let source_head = fixture.repository.head().expect("fixture head must exist").target();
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

    let execution = git_engine::execute_rebase_plan(fixture_path(&fixture), plan)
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
        source_head,
        "sequencer execution must not move the source checkout head"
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

    let paused = git_engine::execute_rebase_plan(fixture_path(&fixture), plan)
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

    let completed = git_engine::continue_rebase_plan(fixture_path(&fixture), pause.clone())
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
fn execute_rebase_plan_retains_a_conflict_sequencer_until_cleanup() {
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

    let error = git_engine::execute_rebase_plan(fixture_path(&fixture), plan)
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
            git_engine::cleanup_rebase_sequencer(&sequencer_path)
                .expect("retained sequencer repository must be cleanable");
            assert!(!sequencer_path.exists(), "cleaned sequencer directory must no longer exist");
        }
        other => panic!("expected durable rebase conflict, got {other:?}"),
    }
}

#[test]
fn parse_rebase_plan_rejects_reordering_across_a_merge_commit() {
    let fixture = linear_fixture("merge-reorder");
    let branch = fixture
        .repository
        .branch(
            "side",
            &fixture.repository.find_commit(fixture.first).expect("first commit exists"),
            false,
        )
        .expect("side branch must be creatable");
    let side_target = branch.get().target().expect("side branch must target a commit");
    fixture
        .repository
        .set_head_detached(side_target)
        .expect("fixture head must detach to side branch");
    let side_tree = fixture
        .repository
        .find_commit(side_target)
        .expect("side target commit must exist")
        .tree()
        .expect("side target tree must exist");
    fixture
        .repository
        .checkout_tree(side_tree.as_object(), None)
        .expect("side target must check out");
    write_file(&fixture.path, "file.txt", "side\n");
    let side = commit(&fixture.repository, "side", Some(side_target));
    let main = fixture.repository.find_commit(fixture.head).expect("main head must exist");
    fixture.repository.set_head_detached(main.id()).expect("fixture head must detach to main");
    let side_commit = fixture.repository.find_commit(side).expect("side commit must exist");
    let mut index = fixture.repository.index().expect("fixture index must be readable");
    index
        .read_tree(&main.tree().expect("main tree must exist"))
        .expect("main tree must load into index");
    let tree_oid = index.write_tree().expect("merge tree must be writable");
    let tree = fixture.repository.find_tree(tree_oid).expect("merge tree must exist");
    let signature = signature();
    let merge = fixture
        .repository
        .commit(Some("HEAD"), &signature, &signature, "merge", &tree, &[&main, &side_commit])
        .expect("merge commit must succeed");
    write_file(&fixture.path, "file.txt", "after merge\n");
    let after_merge = commit(&fixture.repository, "after merge", Some(merge));

    let mut plan = git_engine::build_rebase_plan(
        fixture_path(&fixture),
        &fixture.base.to_string(),
        &after_merge.to_string(),
    )
    .expect("merge-containing plan must build");
    assert_plan_population(&plan);
    let merge_position = plan
        .steps
        .iter()
        .position(|step| step.commit_oid == merge.to_string())
        .expect("merge commit must appear in the plan");
    assert_eq!(plan.steps[merge_position].action, RebaseAction::Drop);
    let after_position = merge_position + NEXT_POSITION;
    let post_merge_population = plan.steps.iter().skip(after_position).count();
    assert!(
        post_merge_population >= MINIMUM_PLAN_POPULATION,
        "expected a commit after the merge, got {post_merge_population}"
    );
    let after_step = plan.steps.remove(after_position);
    plan.steps.insert(FIRST_STEP_POSITION, after_step);

    let error = git_engine::parse_rebase_plan(fixture_path(&fixture), plan)
        .expect_err("reordering across a merge commit must fail");
    let reorder_rejection_case_count =
        usize::from(matches!(&error, Error::RebasePlanIllegalReorder { .. }));
    assert_eq!(
        reorder_rejection_case_count, EXPECTED_REORDER_REJECTION_CASE_COUNT,
        "unexpected illegal reorder rejection count"
    );
}
