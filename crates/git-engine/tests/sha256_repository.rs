use git_engine::{
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, GitEnvironmentPolicy,
    LOCAL_PULL_REQUEST_REF_PREFIX, LocalPullRequestId,
};
use git2::{ObjectFormat, ObjectType, Oid, Repository, RepositoryInitOptions, Signature};
use shared_types::{DiffFileStatus, DiffTarget, ImageBlobRead};
use tempfile::TempDir;

// see NGG-4257
const TRACKED: &str = "tracked.txt";
const UNTRACKED: &str = "untracked.txt";
const CONTENT: &[u8] = b"sha256\n";
const SUMMARY: &str = "initial";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "gitvane@example.invalid";
const HEAD_REF: &str = "HEAD";
const PULL_REQUEST_ID: &str = "sha256-review";
const EXPECTED_COMMITS: usize = 1;
const EXPECTED_ENTRIES: usize = 1;
const EXPECTED_DIFF_FILES: usize = 1;
const IMAGE: &str = "image.png";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const EDITED_IMAGE_SUFFIX: u8 = 1;
const HISTORY_COMMITS: usize = 640;
const HISTORY_BATCH: usize = 100;

struct Sha256Fixture {
    directory: TempDir,
    repo: Repository,
    commit: String,
}

impl Sha256Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut options = RepositoryInitOptions::new();
        options.object_format(ObjectFormat::Sha256);
        let repo = Repository::init_opts(directory.path(), &options).expect("sha256 repository");
        assert_eq!(repo.object_format(), ObjectFormat::Sha256);
        std::fs::write(directory.path().join(TRACKED), CONTENT).expect("tracked file");
        let mut index = repo.index().expect("index");
        index.add_path(std::path::Path::new(TRACKED)).expect("stage tracked file");
        index.write().expect("write index");
        let tree_id = index.write_tree().expect("write tree");
        let tree = repo.find_tree(tree_id).expect("tree");
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        let commit = repo
            .commit(Some(HEAD_REF), &signature, &signature, SUMMARY, &tree, &[])
            .expect("commit")
            .to_string();
        drop(tree);
        assert_eq!(commit.len(), git_engine::SHA256_OID_HEX_LEN);
        Self { directory, repo, commit }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().expect("utf-8 path")
    }

    fn commit_chain(&self, count: usize) -> usize {
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        let mut parent = self.repo.head().expect("head").peel_to_commit().expect("head commit");
        let tree = parent.tree().expect("tree");
        for ordinal in 0..count {
            let message = format!("{SUMMARY} {ordinal}");
            let id = self
                .repo
                .commit(Some(HEAD_REF), &signature, &signature, &message, &tree, &[&parent])
                .expect("chained commit");
            parent = self.repo.find_commit(id).expect("chained commit object");
        }
        count + EXPECTED_COMMITS
    }

    fn write_untracked(&self) {
        std::fs::write(self.directory.path().join(UNTRACKED), CONTENT).expect("untracked file");
    }
}

#[test]
fn sha256_repository_loads_graph_and_status() {
    let fixture = Sha256Fixture::new();
    fixture.write_untracked();

    let status = git_engine::get_repository_status_with_checkpoint(fixture.path(), &|| Ok(()))
        .expect("sha256 repository status");
    assert_eq!(status.head_sha.as_deref(), Some(fixture.commit.as_str()));
    assert_eq!(status.entries.len(), EXPECTED_ENTRIES);

    let graph = git_engine::get_commit_graph(fixture.path()).expect("sha256 commit graph");
    assert_eq!(graph.len(), EXPECTED_COMMITS);
    assert_eq!(graph[0].sha, fixture.commit);
    assert!(graph[0].parents.is_empty());
}

#[test]
fn sha256_repository_lists_added_file_diff() {
    let fixture = Sha256Fixture::new();
    fixture.write_untracked();
    let mut index = fixture.repo.index().expect("index");
    index.add_path(std::path::Path::new(UNTRACKED)).expect("stage added file");
    index.write().expect("write index");

    let files = git_engine::list_diff_files(fixture.path(), &DiffTarget::IndexToHead)
        .expect("sha256 added file diff");
    assert_eq!(files.len(), EXPECTED_DIFF_FILES);
    assert_eq!(files[0].new_path.as_deref(), Some(UNTRACKED));
    assert_eq!(files[0].status, DiffFileStatus::Added);
    assert!(files[0].identity.is_some());
}

#[test]
fn sha256_repository_creates_local_pull_request_ref() {
    let fixture = Sha256Fixture::new();
    let id = LocalPullRequestId::parse(PULL_REQUEST_ID).expect("pull request id");
    let request = CreateLocalPullRequestRequest {
        id,
        title: PULL_REQUEST_ID.to_owned(),
        base: fixture.commit.clone(),
        head: fixture.commit.clone(),
    };

    let outcome = git_engine::create_local_pull_request(
        fixture.path(),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("sha256 local pull request");
    assert!(matches!(outcome, CreateLocalPullRequestOutcome::Created(_)));
    let reference = fixture
        .repo
        .find_reference(&format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{PULL_REQUEST_ID}"))
        .expect("local pull request ref");
    let target = reference.target().expect("direct ref");
    assert_eq!(target.object_format(), ObjectFormat::Sha256);
}

#[test]
fn sha256_repository_streams_history_with_a_commit_graph() {
    let fixture = Sha256Fixture::new();
    let expected = fixture.commit_chain(HISTORY_COMMITS);
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(fixture.directory.path())
        .args(["commit-graph", "write", "--reachable"])
        .status()
        .expect("git commit-graph");
    assert!(status.success());
    assert!(fixture.repo.path().join("objects/info/commit-graph").is_file());

    let snapshot = git_engine::capture_commit_history_snapshot(fixture.path(), None, || Ok(()))
        .expect("snapshot");
    let mut streamed = Vec::new();
    git_engine::stream_commit_history(
        &snapshot,
        HISTORY_BATCH,
        || Ok(()),
        |_, batch| {
            streamed.extend(batch.iter().map(|node| node.sha.clone()));
            Ok(())
        },
    )
    .expect("sha256 history stream with a commit graph");
    assert!(!streamed.is_empty());
    assert_eq!(streamed.len(), expected);
    assert_eq!(streamed.iter().collect::<std::collections::HashSet<_>>().len(), expected);
    assert!(streamed.iter().all(|sha| sha.len() == git_engine::SHA256_OID_HEX_LEN));
    assert_eq!(streamed.last(), Some(&fixture.commit));
}

#[test]
fn sha256_repository_previews_an_edited_working_image() {
    let _snapshot_test = crate::image_blob::isolate_snapshots();
    let fixture = Sha256Fixture::new();
    let image = fixture.directory.path().join(IMAGE);
    std::fs::write(&image, PNG_SIGNATURE).expect("initial image");
    let mut index = fixture.repo.index().expect("index");
    index.add_path(std::path::Path::new(IMAGE)).expect("stage image");
    index.write().expect("write index");
    let mut changed = PNG_SIGNATURE.to_vec();
    changed.push(EDITED_IMAGE_SUFFIX);
    std::fs::write(&image, &changed).expect("edited image");

    let file = git_engine::get_diff_file(fixture.path(), &DiffTarget::WorkdirToIndex, IMAGE)
        .expect("sha256 image diff");
    let hash = file.new_blob.expect("new blob").oid.expect("working image object id");
    let expected = Oid::hash_object_ext(ObjectType::Blob, &changed, ObjectFormat::Sha256)
        .expect("sha256 content hash");
    assert_eq!(hash, expected.to_string());
    assert!(matches!(
        git_engine::read_image_blob(fixture.path(), &hash).expect("sha256 image preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == changed
    ));
}

#[test]
fn sha256_repository_status_identity_matches_index_for_unmodified_file() {
    let fixture = Sha256Fixture::new();

    let snapshot = git_engine::get_status_snapshot(fixture.path(), &[TRACKED.to_owned()])
        .expect("sha256 status snapshot");
    assert_eq!(snapshot.identities.len(), EXPECTED_ENTRIES);
    let identity = &snapshot.identities[0];
    assert!(identity.index_oid.is_some());
    assert_eq!(identity.workdir_oid, identity.index_oid);
}
