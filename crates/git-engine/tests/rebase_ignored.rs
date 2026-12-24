use std::{fs, path::Path};

use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::ConsequenceBlocker;
use tempfile::TempDir;
use test_support::{configure_identity, signature};

const COMMITTER_NAME: &str = "Rebase fixture";
const COMMITTER_EMAIL: &str = "rebase@example.test";
const TRACKED_PATH: &str = "file.txt";
const IGNORED_PATH: &str = "__pycache__/x.pyc";
const COLLISION_PATH: &str = "collision.txt";
const BASE_CONTENT: &str = "base\n";
const TOPIC_CONTENT: &str = "topic\n";
const LOCAL_CONTENT: &str = "local\n";
const UPSTREAM_CONTENT: &str = "upstream\n";
const UPSTREAM_BRANCH: &str = "upstream";
const EXCLUDE_PATH: &str = "info/exclude";
const EXCLUDE_CONTENT: &str = "__pycache__/\n";

struct Fixture {
    directory: TempDir,
    repository: Repository,
    topic: Oid,
    upstream: Oid,
}

impl Fixture {
    fn new(upstream_path: Option<&str>, exclude_content: &str) -> Self {
        let (directory, repository) = test_support::repository();
        configure_identity(&repository, COMMITTER_NAME, COMMITTER_EMAIL);
        fs::write(repository.path().join(EXCLUDE_PATH), exclude_content).unwrap();
        let base = commit_tracked(&repository, "base", BASE_CONTENT);
        let topic = commit_tracked(&repository, "topic", TOPIC_CONTENT);
        let upstream = match upstream_path {
            Some(path) => {
                let base_commit = repository.find_commit(base).unwrap();
                let base_tree = base_commit.tree().unwrap();
                let mut builder = repository.treebuilder(Some(&base_tree)).unwrap();
                let blob = repository.blob(UPSTREAM_CONTENT.as_bytes()).unwrap();
                builder.insert(path, blob, git2::FileMode::Blob.into()).unwrap();
                let tree = repository.find_tree(builder.write().unwrap()).unwrap();
                let signature = signature(COMMITTER_NAME, COMMITTER_EMAIL);
                let upstream = repository
                    .commit(None, &signature, &signature, "upstream", &tree, &[&base_commit])
                    .unwrap();
                let upstream_commit = repository.find_commit(upstream).unwrap();
                repository.branch(UPSTREAM_BRANCH, &upstream_commit, false).unwrap();
                upstream
            }
            None => base,
        };
        Self { directory, repository, topic, upstream }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn rebase(&self) -> Result<shared_types::RebaseExecution, Error> {
        let plan = git_engine::build_rebase_plan(
            self.path(),
            &self.upstream.to_string(),
            &self.topic.to_string(),
        )?;
        assert!(!plan.steps.is_empty());
        git_engine::execute_rebase_plan(
            self.path(),
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
    }
}

fn commit_tracked(repository: &Repository, message: &str, content: &str) -> Oid {
    test_support::write_and_stage(repository, TRACKED_PATH, content);
    test_support::commit_index(repository, message, &signature(COMMITTER_NAME, COMMITTER_EMAIL))
}

#[test]
fn ignored_files_survive_rebase_and_do_not_block_drop_preview() {
    let fixture = Fixture::new(None, EXCLUDE_CONTENT);
    let ignored = fixture.directory.path().join(IGNORED_PATH);
    fs::create_dir_all(ignored.parent().unwrap()).unwrap();
    fs::write(&ignored, LOCAL_CONTENT).unwrap();
    assert!(
        fixture
            .repository
            .status_file(Path::new(IGNORED_PATH))
            .unwrap()
            .contains(git2::Status::IGNORED)
    );
    let preview =
        git_engine::preview_drop_commit(fixture.path(), &fixture.topic.to_string()).unwrap();
    let population = preview.discarded_commits.len();
    assert!(population > 0);
    assert!(
        !preview
            .blockers
            .iter()
            .any(|blocker| matches!(blocker, ConsequenceBlocker::DirtyWorktree))
    );

    fixture.rebase().unwrap();

    assert_eq!(fs::read_to_string(ignored).unwrap(), LOCAL_CONTENT);
    assert_eq!(
        fs::read_to_string(fixture.directory.path().join(TRACKED_PATH)).unwrap(),
        TOPIC_CONTENT
    );
}

#[test]
fn untracked_file_that_would_be_overwritten_is_named_and_preserved() {
    let fixture = Fixture::new(Some(COLLISION_PATH), EXCLUDE_CONTENT);
    let path = fixture.directory.path().join(COLLISION_PATH);
    fs::write(&path, LOCAL_CONTENT).unwrap();
    assert!(
        fixture
            .repository
            .status_file(Path::new(COLLISION_PATH))
            .unwrap()
            .contains(git2::Status::WT_NEW)
    );
    let previous_head = fixture.repository.head().unwrap().target();
    let previous_index = fs::read(fixture.repository.path().join("index")).unwrap();

    let error = fixture.rebase().unwrap_err();

    assert!(matches!(error, Error::Rebase { detail, .. } if detail.contains(COLLISION_PATH)));
    assert_eq!(fixture.repository.head().unwrap().target(), previous_head);
    assert_eq!(fs::read(fixture.repository.path().join("index")).unwrap(), previous_index);
    assert_eq!(fs::read_to_string(path).unwrap(), LOCAL_CONTENT);
    let recoveries = git_engine::list_rebase_recoveries(fixture.path()).unwrap();
    assert_eq!(recoveries.entries.len(), 0);
    let references = fixture
        .repository
        .references_glob("refs/ngg/rebase/*/*")
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(references.len(), 0);
}

#[test]
fn a_native_rebase_never_overwrites_an_ignored_file() {
    let fixture = Fixture::new(Some(COLLISION_PATH), COLLISION_PATH);
    let path = fixture.directory.path().join(COLLISION_PATH);
    fs::write(&path, LOCAL_CONTENT).unwrap();

    let error = git_engine::run_native_rebase(
        fixture.path(),
        &fixture.upstream.to_string(),
        &fixture.topic.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::Rebase { cause: shared_errors::RebaseCause::CheckoutCollision, .. }
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), LOCAL_CONTENT);
    assert_eq!(fixture.repository.head().unwrap().target(), Some(fixture.topic));
}

const ENV_PATH: &str = "local.env";
const ENV_EXCLUDE: &str = "*.env\n";
const OTHER_PATH: &str = "other.txt";

#[test]
fn a_native_rebase_never_overwrites_a_file_an_earlier_commit_added() {
    let fixture = Fixture::new(Some(OTHER_PATH), ENV_EXCLUDE);
    test_support::write_and_stage(&fixture.repository, ENV_PATH, TOPIC_CONTENT);
    let author = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    test_support::commit_index(&fixture.repository, "adds", &author);
    let mut index = fixture.repository.index().unwrap();
    index.remove_path(Path::new(ENV_PATH)).unwrap();
    index.write().unwrap();
    let head = test_support::commit_index(&fixture.repository, "removes", &author);
    let path = fixture.directory.path().join(ENV_PATH);
    fs::write(&path, LOCAL_CONTENT).unwrap();

    let error = git_engine::run_native_rebase(
        fixture.path(),
        &fixture.upstream.to_string(),
        &head.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::Rebase { cause: shared_errors::RebaseCause::CheckoutCollision, .. }
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), LOCAL_CONTENT);
    assert_eq!(fixture.repository.head().unwrap().target(), Some(head));
}

#[cfg(unix)]
#[test]
fn a_tracked_link_that_becomes_a_folder_is_not_a_collision() {
    let fixture = Fixture::new(None, EXCLUDE_CONTENT);
    let root = fixture.directory.path();
    let author = signature(COMMITTER_NAME, COMMITTER_EMAIL);
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/x"), LOCAL_CONTENT).unwrap();
    std::os::unix::fs::symlink("real", root.join("link")).unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.add_path(Path::new("link")).unwrap();
    index.write().unwrap();
    test_support::commit_index(&fixture.repository, "link", &author);
    let base = fixture.repository.find_commit(fixture.topic).unwrap();
    let blob = fixture.repository.blob(UPSTREAM_CONTENT.as_bytes()).unwrap();
    let mut folder = fixture.repository.treebuilder(None).unwrap();
    folder.insert("x", blob, git2::FileMode::Blob.into()).unwrap();
    let folder = folder.write().unwrap();
    let mut top = fixture.repository.treebuilder(Some(&base.tree().unwrap())).unwrap();
    top.insert("link", folder, git2::FileMode::Tree.into()).unwrap();
    let tree = fixture.repository.find_tree(top.write().unwrap()).unwrap();
    let target =
        fixture.repository.commit(None, &author, &author, "folder", &tree, &[&base]).unwrap();

    git_engine::require_no_ignored_collision(fixture.path(), &target.to_string()).unwrap();
}
