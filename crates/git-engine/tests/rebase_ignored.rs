use std::{fs, path::Path};

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::ConsequenceBlocker;
use tempfile::TempDir;

const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const COMMITTER_NAME: &str = "Rebase fixture";
const COMMITTER_EMAIL: &str = "rebase@example.test";
const TRACKED_PATH: &str = "file.txt";
const IGNORED_PATH: &str = "__pycache__/x.pyc";
const COLLISION_PATH: &str = "collision.txt";
const UNTRACKED_PATH: &str = "notes.txt";
const BASE_CONTENT: &str = "base\n";
const TOPIC_CONTENT: &str = "topic\n";
const LOCAL_CONTENT: &str = "local\n";
const UPSTREAM_CONTENT: &str = "upstream\n";
const UPSTREAM_BRANCH: &str = "upstream";
const EXCLUDE_PATH: &str = "info/exclude";
const EXCLUDE_CONTENT: &str = "__pycache__/\n";
const EXCLUDE_COLLISION_CONTENT: &str = "__pycache__/\ncollision.txt\n";

struct Fixture {
    directory: TempDir,
    repository: Repository,
    topic: Oid,
    upstream: Oid,
}

impl Fixture {
    fn new(upstream_path: Option<&str>, exclude_content: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        configure_committer(&repository);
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
                let signature = signature();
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

fn signature() -> Signature<'static> {
    Signature::now("Rebase fixture", "rebase@example.test").unwrap()
}

fn commit_tracked(repository: &Repository, message: &str, content: &str) -> Oid {
    fs::write(repository.workdir().unwrap().join(TRACKED_PATH), content).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(TRACKED_PATH)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parents = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = signature();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents.iter().collect::<Vec<_>>(),
        )
        .unwrap()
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
fn unrelated_untracked_file_survives_rebase() {
    let fixture = Fixture::new(None, EXCLUDE_CONTENT);
    let path = fixture.directory.path().join(UNTRACKED_PATH);
    fs::write(&path, LOCAL_CONTENT).unwrap();

    fixture.rebase().unwrap();

    assert_eq!(fs::read_to_string(path).unwrap(), LOCAL_CONTENT);
}

#[test]
fn ignored_file_that_would_be_overwritten_is_replaced() {
    let fixture = Fixture::new(Some(COLLISION_PATH), EXCLUDE_COLLISION_CONTENT);
    let path = fixture.directory.path().join(COLLISION_PATH);
    fs::write(&path, LOCAL_CONTENT).unwrap();
    assert!(
        fixture
            .repository
            .status_file(Path::new(COLLISION_PATH))
            .unwrap()
            .contains(git2::Status::IGNORED)
    );
    fixture.rebase().unwrap();

    assert_eq!(fs::read_to_string(path).unwrap(), UPSTREAM_CONTENT);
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

fn configure_committer(repository: &Repository) {
    let mut config = repository.config().unwrap();
    config.set_str(USER_NAME_KEY, COMMITTER_NAME).unwrap();
    config.set_str(USER_EMAIL_KEY, COMMITTER_EMAIL).unwrap();
}
