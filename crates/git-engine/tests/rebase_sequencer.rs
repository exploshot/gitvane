use std::path::{Path, PathBuf};
use std::process;

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::{RebaseAction, RebasePlan};

const EXPECTED_LINEAR_STEP_COUNT: usize = 3;
const EXPECTED_EXECUTED_STEP_COUNT: u32 = 3;
const FIRST_STEP_POSITION: usize = 0;
const SECOND_STEP_POSITION: usize = 1;
const THIRD_STEP_POSITION: usize = 2;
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

fn commit(repository: &Repository, message: &str, parent: Option<Oid>) -> Oid {
    let mut index = repository.index().expect("index must be readable");
    index.add_path(Path::new("file.txt")).expect("fixture file must be stageable");
    index.write().expect("fixture index must be writable");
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
    write_file(&path, "file.txt", "first\n");
    let first = commit(&repository, "first", Some(base));
    write_file(&path, "file.txt", "second\n");
    let second = commit(&repository, "second", Some(first));
    write_file(&path, "file.txt", "third\n");
    let head = commit(&repository, "third", Some(second));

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
fn parse_rebase_plan_rejects_empty_unknown_and_outside_steps() {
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
    assert!(matches!(empty_error, Error::Rebase { .. }));

    let mut unknown = plan.clone();
    unknown.steps[FIRST_STEP_POSITION].commit_oid = Oid::zero().to_string();
    let unknown_error = git_engine::parse_rebase_plan(fixture_path(&fixture), unknown)
        .expect_err("unknown oids must be rejected");
    assert!(matches!(unknown_error, Error::Rebase { .. }));

    let mut outside = plan;
    outside.steps[FIRST_STEP_POSITION].commit_oid = fixture.base.to_string();
    let outside_error = git_engine::parse_rebase_plan(fixture_path(&fixture), outside)
        .expect_err("commits outside the range must be rejected");
    assert!(matches!(outside_error, Error::Rebase { .. }));
}

#[test]
fn execute_rebase_plan_replays_into_an_isolated_detached_head() {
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

    let execution = git_engine::execute_rebase_plan(fixture_path(&fixture), plan)
        .expect("isolated rebase execution must succeed");
    assert_eq!(execution.applied_step_count, EXPECTED_EXECUTED_STEP_COUNT);
    assert_ne!(execution.sequencer_head_oid, fixture.head.to_string());
    assert_eq!(
        fixture.repository.head().expect("fixture head must remain readable").target(),
        source_head,
        "sequencer execution must not move the source checkout head"
    );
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
    assert!(matches!(error, Error::Rebase { .. }));
}
