use std::sync::Arc;

use git2::{Oid, Repository, Signature, Time};
use tempfile::TempDir;
use workspace_runtime::branch_review::BranchReview;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const BRANCH: &str = "feature";
const BRANCH_REF: &str = "refs/heads/feature";
const MODE: i32 = 0o100644;
const FILE: &str = "src.txt";
const RENAMED_FILE: &str = "moved.txt";
const BODY: &str = "note";
const ORIGINAL: &str = "a\nb\nc\nd\ne\nf\n";
const SHIFTED: &str = "x\ny\na\nb\nc\nd\ne\nf\n";
const THREAD_LINE: u64 = 3;
const SHIFTED_PLACE: &str = "src.txt:5";
const RENAMED_PLACE: &str = "moved.txt:3";
const NEWLINE_ONLY_LINES: usize = 1_000_001;

struct Fixture {
    _directory: TempDir,
    repository: Repository,
    review: BranchReview,
}

fn commit(repository: &Repository, parent: Option<Oid>, files: &[(&str, &str)]) -> Oid {
    let mut builder = repository.treebuilder(None).expect("builder");
    for (name, content) in files {
        let blob = repository.blob(content.as_bytes()).expect("blob");
        builder.insert(name, blob, MODE).expect("entry");
    }
    let tree = repository.find_tree(builder.write().expect("tree id")).expect("tree");
    let parents =
        parent.map(|oid| vec![repository.find_commit(oid).expect("parent")]).unwrap_or_default();
    let references = parents.iter().collect::<Vec<_>>();
    let signature =
        Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).expect("signature");
    repository
        .commit(Some(BRANCH_REF), &signature, &signature, "fixture", &tree, &references)
        .expect("commit")
}

fn fixture(files: &[(&str, &str)]) -> Fixture {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    commit(&repository, None, files);
    let path = path.canonicalize().expect("canonical");
    let scope = RepositoryScope::default();
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("grant");
    let admission = Arc::new(scope.admit(&path).expect("admission"));
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let review = BranchReview::open(store, &admission, BRANCH).expect("review");
    Fixture { _directory: directory, repository, review }
}

fn advance(fixture: &Fixture, files: &[(&str, &str)]) -> Oid {
    let parent = fixture.repository.refname_to_id(BRANCH_REF).expect("branch");
    commit(&fixture.repository, Some(parent), files)
}

#[tokio::test]
async fn thread_follows_a_line_shift_after_the_head_moves() {
    let fixture = fixture(&[(FILE, ORIGINAL)]);
    fixture.review.open_thread(FILE, THREAD_LINE, BODY).await.expect("open");
    advance(&fixture, &[(FILE, SHIFTED)]);
    let snapshot = fixture.review.snapshot().await.expect("snapshot");
    assert_eq!(snapshot.threads.len(), 1);
    assert_eq!(snapshot.threads[0].anchor, SHIFTED_PLACE);
    assert_eq!(snapshot.reanchored_threads, 1);
    let again = fixture.review.snapshot().await.expect("again");
    assert_eq!((again.threads.len(), again.reanchored_threads), (1, 0));
}

#[tokio::test]
async fn thread_follows_a_renamed_file() {
    let fixture = fixture(&[(FILE, ORIGINAL)]);
    fixture.review.open_thread(FILE, THREAD_LINE, BODY).await.expect("open");
    advance(&fixture, &[(RENAMED_FILE, ORIGINAL)]);
    let snapshot = fixture.review.snapshot().await.expect("snapshot");
    assert_eq!(snapshot.threads.len(), 1);
    assert_eq!(snapshot.threads[0].anchor, RENAMED_PLACE);
    assert_eq!(snapshot.outdated_threads, 0);
}

#[tokio::test]
async fn thread_on_a_removed_file_is_outdated() {
    let fixture = fixture(&[(FILE, ORIGINAL), ("other.txt", "keep\n")]);
    fixture.review.open_thread(FILE, THREAD_LINE, BODY).await.expect("open");
    advance(&fixture, &[("other.txt", "keep\n")]);
    let snapshot = fixture.review.snapshot().await.expect("snapshot");
    assert_eq!((snapshot.threads.len(), snapshot.outdated_threads), (0, 1));
}

#[tokio::test]
async fn thread_with_a_pruned_bound_commit_is_stale() {
    let fixture = fixture(&[(FILE, ORIGINAL)]);
    let bound = fixture.repository.refname_to_id(BRANCH_REF).expect("branch");
    fixture.review.open_thread(FILE, THREAD_LINE, BODY).await.expect("open");
    advance(&fixture, &[(FILE, SHIFTED)]);
    let hex = bound.to_string();
    let object = fixture.repository.path().join("objects").join(&hex[..2]).join(&hex[2..]);
    std::fs::remove_file(object).expect("remove bound commit");
    let snapshot = fixture.review.snapshot().await.expect("snapshot");
    assert_eq!((snapshot.threads.len(), snapshot.stale_threads), (0, 1));
}

#[tokio::test]
async fn newline_heavy_file_is_outdated_without_failing_the_snapshot() {
    let heavy = "\n".repeat(NEWLINE_ONLY_LINES);
    let fixture = fixture(&[(FILE, &heavy)]);
    fixture.review.open_thread(FILE, THREAD_LINE, BODY).await.expect("open");
    advance(&fixture, &[(FILE, ORIGINAL)]);
    let snapshot = fixture.review.snapshot().await.expect("snapshot");
    assert_eq!((snapshot.threads.len(), snapshot.outdated_threads), (0, 1));
}
