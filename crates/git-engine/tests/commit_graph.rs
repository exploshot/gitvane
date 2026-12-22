use std::path::{Path, PathBuf};
use std::process;

use git2::{Oid, Repository};
use test_support::test_signature;

#[cfg(unix)]
const UNREADABLE_DIRECTORY_MODE: u32 = 0o000;

#[cfg(unix)]
struct RestorePermissions {
    path: PathBuf,
    permissions: std::fs::Permissions,
}

#[cfg(unix)]
impl RestorePermissions {
    fn deny(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let permissions =
            std::fs::metadata(&path).expect("directory metadata must load").permissions();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(UNREADABLE_DIRECTORY_MODE))
            .expect("directory permissions must change");
        Self { path, permissions }
    }
}

#[cfg(unix)]
impl Drop for RestorePermissions {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, self.permissions.clone());
    }
}

#[cfg(unix)]
struct RemoveDirectory(PathBuf);

#[cfg(unix)]
impl Drop for RemoveDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const COMMIT_FILE: &str = "commit-graph.txt";
const BASE_CONTENT: &str = "base\n";
const TAG_CONTENT: &str = "tag\n";
const LINKED_WORKTREE_BRANCH: &str = "linked-worktree";
const LINKED_WORKTREE_CONTENT: &str = "linked worktree\n";
const LINKED_WORKTREE_NAME: &str = "linked-worktree";
const LINKED_WORKTREE_PATH: &str = "linked-worktree";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const ANNOTATED_COMMIT_TAG: &str = "annotated-commit";
const MINIMUM_FIXTURE_COMMIT_COUNT: usize = 1;
const EXPECTED_EMPTY_REFERENCE_COUNT: usize = 0;

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-commit-graph-{name}-{}", process::id()));
    path
}

fn write_file(repo_path: &Path, content: &str) {
    std::fs::write(repo_path.join(COMMIT_FILE), content).expect("fixture file must be writable");
}

fn stage(repo: &Repository) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(COMMIT_FILE)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn commit(
    repo: &Repository,
    update_ref: Option<&str>,
    content: &str,
    message: &str,
    parents: &[&git2::Commit<'_>],
) -> Oid {
    write_file(repo.workdir().expect("repository workdir must exist"), content);
    stage(repo);

    let mut index = repo.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(update_ref, &signature, &signature, message, &tree, parents)
        .expect("commit must succeed")
}

fn build_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    Fixture { path, repo }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

fn assert_graph_population(
    fixture: &Fixture,
    expected_commits: &[Oid],
) -> Vec<shared_types::CommitNode> {
    let nodes = git_engine::get_commit_graph(repo_path(fixture)).expect("commit graph must load");
    let returned_population = nodes.len();
    let expected_population = expected_commits.len();
    assert_eq!(
        returned_population, expected_population,
        "commit graph must include every distinct fixture commit"
    );

    nodes
}

#[test]
fn get_commit_graph_dereferences_an_annotated_commit_tag() {
    let fixture = build_fixture("annotated-commit-tag");
    let base_oid = commit(&fixture.repo, Some("HEAD"), BASE_CONTENT, "base", &[]);
    let base = fixture.repo.find_commit(base_oid).expect("base commit must be findable");
    let tagged_oid = commit(&fixture.repo, None, TAG_CONTENT, "tagged", &[&base]);
    let tagged_commit =
        fixture.repo.find_commit(tagged_oid).expect("tagged commit must be findable");
    let signature = test_signature();
    fixture
        .repo
        .tag(
            ANNOTATED_COMMIT_TAG,
            tagged_commit.as_object(),
            &signature,
            "annotated commit tag",
            false,
        )
        .expect("annotated commit tag must be creatable");
    let expected_commits = [base_oid, tagged_oid];
    let fixture_population = expected_commits.len();
    assert!(
        fixture_population >= MINIMUM_FIXTURE_COMMIT_COUNT,
        "expected a populated annotated-tag fixture, got {fixture_population} commits"
    );

    let nodes = assert_graph_population(&fixture, &expected_commits);
    let tagged_sha = tagged_oid.to_string();

    assert!(
        nodes.iter().any(|node| node.sha == tagged_sha),
        "commit graph must contain the annotated tag commit"
    );
}

#[test]
fn get_commit_graph_includes_a_detached_linked_worktree_head_tip() {
    let fixture = build_fixture("detached-linked-worktree-head");
    let base_oid = commit(&fixture.repo, Some("HEAD"), BASE_CONTENT, "base", &[]);
    let base = fixture.repo.find_commit(base_oid).expect("base commit must be findable");
    let linked_branch = fixture
        .repo
        .branch(LINKED_WORKTREE_BRANCH, &base, false)
        .expect("linked worktree branch must be creatable");
    let linked_path = fixture.path.join(LINKED_WORKTREE_PATH);
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(linked_branch.get()));
    fixture
        .repo
        .worktree(LINKED_WORKTREE_NAME, &linked_path, Some(&options))
        .expect("linked worktree must be creatable");

    let linked_repo = Repository::open(&linked_path).expect("linked repository must be openable");
    linked_repo
        .set_head_detached(base_oid)
        .expect("linked worktree HEAD must detach at the base commit");
    let linked_base =
        linked_repo.find_commit(base_oid).expect("linked base commit must be findable");
    let linked_oid = commit(
        &linked_repo,
        Some("HEAD"),
        LINKED_WORKTREE_CONTENT,
        "linked worktree detached",
        &[&linked_base],
    );
    let expected_commits = [base_oid, linked_oid];
    let fixture_population = expected_commits.len();
    assert!(
        fixture_population >= MINIMUM_FIXTURE_COMMIT_COUNT,
        "expected a populated linked-worktree fixture, got {fixture_population} commits"
    );

    let nodes = assert_graph_population(&fixture, &expected_commits);
    let linked_sha = linked_oid.to_string();

    assert!(
        nodes.iter().any(|node| node.sha == linked_sha),
        "commit graph must contain the detached linked-worktree commit"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_linked_worktree_does_not_block_main_history_refs_or_status() {
    let fixture = build_fixture("unreadable-linked-worktree");
    let base_oid = commit(&fixture.repo, Some("HEAD"), BASE_CONTENT, "base", &[]);
    fixture.repo.set_head_detached(base_oid).expect("main HEAD must detach");
    let base = fixture.repo.find_commit(base_oid).expect("base commit must exist");
    let linked_branch = fixture
        .repo
        .branch(LINKED_WORKTREE_BRANCH, &base, false)
        .expect("linked branch must be created");
    let linked_path = scratch_repo_path("unreadable-linked-checkout");
    let _ = std::fs::remove_dir_all(&linked_path);
    let _checkout_cleanup = RemoveDirectory(linked_path.clone());
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(linked_branch.get()));
    fixture
        .repo
        .worktree(LINKED_WORKTREE_NAME, &linked_path, Some(&options))
        .expect("linked worktree must be created");
    let linked_repo = Repository::open(&linked_path).expect("linked repository must open");
    linked_repo.set_head_detached(base_oid).expect("linked HEAD must detach");
    let linked_base = linked_repo.find_commit(base_oid).expect("linked base must exist");
    let linked_oid = commit(
        &linked_repo,
        Some("HEAD"),
        LINKED_WORKTREE_CONTENT,
        "unreachable linked tip",
        &[&linked_base],
    );
    let directories = [
        linked_path,
        fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(LINKED_WORKTREE_NAME),
    ];
    let expected_commits = [base_oid];
    let reference_population =
        fixture.repo.references().expect("main references must enumerate").count();
    assert!(reference_population >= MINIMUM_FIXTURE_COMMIT_COUNT);
    assert_ne!(linked_oid, base_oid);

    for directory in directories {
        let _restore = RestorePermissions::deny(directory);
        let nodes = assert_graph_population(&fixture, &expected_commits);
        assert_eq!(nodes[0].sha, base_oid.to_string());
        let status =
            git_engine::get_repository_status(repo_path(&fixture)).expect("main status must load");
        assert_eq!(status.head_sha.as_deref(), Some(base_oid.to_string().as_str()));
        let branches = git_engine::list_branches_with_checkpoint(repo_path(&fixture), &|| Ok(()))
            .expect("main refs must load");
        assert!(!branches.is_empty());
    }
}

#[test]
fn get_commit_graph_returns_an_empty_graph_for_an_empty_repository() {
    let fixture = build_fixture("empty-repository");
    let reference_count = fixture
        .repo
        .references()
        .expect("empty repository references must be readable")
        .collect::<Result<Vec<_>, _>>()
        .expect("empty repository references must be valid")
        .len();
    assert_eq!(
        reference_count, EXPECTED_EMPTY_REFERENCE_COUNT,
        "empty repository fixture must not contain references"
    );

    let nodes = git_engine::get_commit_graph(repo_path(&fixture)).expect("empty graph must load");
    let graph_population = nodes.len();
    assert_eq!(
        graph_population, reference_count,
        "empty repository graph population must match its reference population"
    );
    assert!(nodes.is_empty(), "empty repository graph must contain no nodes");
}
