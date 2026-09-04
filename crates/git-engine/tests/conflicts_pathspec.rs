use std::path::{Path, PathBuf};
use std::process;

use git2::{build::CheckoutBuilder, Oid, Repository, Signature};
use shared_types::{ConflictResolution, ConflictResolutionChoice};

const EXPECTED_CONFLICT_COUNT: usize = 1;
const CONFLICT_PATH: &str = "foo[ab].txt";
const UNTOUCHED_PATH: &str = "fooa.txt";
const BASE_CONFLICT_CONTENT: &str = "shared\n";
const BASE_UNTOUCHED_CONTENT: &str = "tracked\n";
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";
const USER_EDIT_CONTENT: &[u8] = b"user edits must survive\n";

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path() -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-conflicts-pathspec-{}", process::id()));
    path
}

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn write_file(repo_path: &Path, relative_path: &str, content: &[u8]) {
    std::fs::write(repo_path.join(relative_path), content).expect("fixture file must be writable");
}

fn stage(repo: &Repository, relative_path: &str) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(relative_path)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn commit(
    repo: &Repository,
    update_ref: Option<&str>,
    message: &str,
    parent: &git2::Commit<'_>,
) -> Oid {
    let mut index = repo.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(update_ref, &signature, &signature, message, &tree, &[parent])
        .expect("commit must succeed")
}

fn build_fixture() -> Fixture {
    let path = scratch_repo_path();
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    {
        write_file(&path, CONFLICT_PATH, BASE_CONFLICT_CONTENT.as_bytes());
        write_file(&path, UNTOUCHED_PATH, BASE_UNTOUCHED_CONTENT.as_bytes());
        stage(&repo, CONFLICT_PATH);
        stage(&repo, UNTOUCHED_PATH);

        let signature = test_signature();
        let mut index = repo.index().expect("index must be readable");
        let base_tree_oid = index.write_tree().expect("base tree must be writable from index");
        let base_tree = repo.find_tree(base_tree_oid).expect("base tree must be findable");
        let base_oid = repo
            .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
            .expect("base commit must succeed");
        let base = repo.find_commit(base_oid).expect("base commit must be findable");

        write_file(&path, CONFLICT_PATH, OURS_CONTENT.as_bytes());
        stage(&repo, CONFLICT_PATH);
        commit(&repo, Some("HEAD"), "ours", &base);
        let ours =
            repo.head().expect("HEAD must be readable").peel_to_commit().expect("HEAD must peel");

        write_file(&path, CONFLICT_PATH, THEIRS_CONTENT.as_bytes());
        stage(&repo, CONFLICT_PATH);
        let theirs_oid = commit(&repo, Some("refs/heads/theirs"), "theirs", &base);
        let theirs = repo.find_commit(theirs_oid).expect("their commit must be findable");

        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("ours must checkout");
        let annotated =
            repo.find_annotated_commit(theirs.id()).expect("their commit must be annotatable");
        repo.merge(&[&annotated], None, None).expect("merge must produce a conflict");
    }

    Fixture { path, repo }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

#[test]
fn resolve_merge_conflicts_treats_checkout_pathspec_as_literal() {
    let fixture = build_fixture();
    let conflicts =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("conflicts must enumerate");
    let conflict_population = conflicts.len();
    assert!(conflict_population >= 1, "expected at least one conflict, got {conflict_population}");
    assert_eq!(conflict_population, EXPECTED_CONFLICT_COUNT, "unexpected conflict count");
    let conflict = conflicts.into_iter().next().expect("fixture conflict must be present");
    assert_eq!(conflict.path, CONFLICT_PATH, "fixture must conflict at the literal path");

    write_file(&fixture.path, UNTOUCHED_PATH, USER_EDIT_CONTENT);
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("literal path resolution must succeed");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear index conflict stages");

    let resolved_content =
        std::fs::read(fixture.path.join(CONFLICT_PATH)).expect("resolved file must be readable");
    assert_eq!(resolved_content, OURS_CONTENT.as_bytes(), "conflicted file must use ours");

    let untouched_content =
        std::fs::read(fixture.path.join(UNTOUCHED_PATH)).expect("untouched file must be readable");
    assert_eq!(untouched_content, USER_EDIT_CONTENT, "unrelated user edits must remain unchanged");
}
