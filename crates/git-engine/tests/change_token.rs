use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use git2::{Repository, Signature, WorktreeAddOptions, WorktreePruneOptions};

const TRACKED: &str = "tracked.txt";
const TRACKED_IGNORED: &str = "target/retained.txt";
const INITIAL: &[u8] = b"base\n";
const FIXTURE_TIME: u64 = 1_650_000_000;

struct Fixture {
    directory: tempfile::TempDir,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::init(directory.path()).unwrap();
        let fixture = Self { directory, repo };
        fixture.write(".gitignore", b"/target/\n/node_modules/\n/worktrees/\n*.cache\n");
        fixture.write(TRACKED, INITIAL);
        fixture.write(TRACKED_IGNORED, INITIAL);
        fixture.stage(".gitignore");
        fixture.stage(TRACKED);
        fixture.stage(TRACKED_IGNORED);
        fixture.commit("initial");
        assert_eq!(fixture.repo.index().unwrap().len(), 3, "tracked fixture population");
        fixture
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn write(&self, relative: &str, content: &[u8]) {
        let path = self.directory.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn edit_at(&self, relative: &str, content: &[u8], tick: u64) {
        self.write(relative, content);
        let file = std::fs::File::options()
            .write(true)
            .open(self.directory.path().join(relative))
            .unwrap();
        file.set_times(
            std::fs::FileTimes::new()
                .set_modified(UNIX_EPOCH + Duration::from_secs(FIXTURE_TIME + tick)),
        )
        .unwrap();
    }

    fn stage(&self, relative: &str) {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(relative)).unwrap();
        index.write().unwrap();
    }

    fn commit(&self, message: &str) -> git2::Oid {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = self.repo.find_tree(tree_id).unwrap();
        let signature = Signature::now("Change token", "token@example.test").unwrap();
        let parents = match self.repo.head() {
            Ok(head) => vec![head.peel_to_commit().unwrap()],
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => Vec::new(),
            Err(error) => panic!("unexpected HEAD error: {error}"),
        };
        let parents: Vec<_> = parents.iter().collect();
        self.repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
    }

    fn token(&self) -> String {
        let token = git_engine::get_repository_change_token(self.path()).unwrap();
        assert_eq!(token.len(), 40, "opaque token byte count");
        assert!(token.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        token
    }
}

#[test]
fn change_token_is_stable_without_changes_and_ignores_build_output_churn() {
    let fixture = Fixture::new();
    fixture.write("target/build/output.bin", b"first");
    fixture.write("node_modules/package/index.js", b"first");
    let before = fixture.token();
    assert_eq!(fixture.token(), before);
    fixture.write("target/build/output.bin", b"different ignored length\xff");
    fixture.write("target/new/deep/file.bin", b"new");
    fixture.write("session.cache", b"ignored");
    std::fs::remove_dir_all(fixture.directory.path().join("node_modules")).unwrap();
    assert_eq!(fixture.token(), before);
}

#[test]
fn repeated_same_size_edits_to_already_modified_files_change_the_token() {
    let fixture = Fixture::new();
    let initial = fixture.token();
    fixture.edit_at(TRACKED, b"one!\n", 1);
    let first = fixture.token();
    fixture.edit_at(TRACKED, b"two!\n", 2);
    let second = fixture.token();
    assert_ne!(initial, first);
    assert_ne!(first, second);
    let status = git_engine::get_repository_status(fixture.path()).unwrap();
    assert_eq!(status.entries.len(), 1, "one modified path throughout");
    assert_eq!(status.entries[0].path, TRACKED);
    assert_eq!(fixture.token(), second);
}

#[test]
fn force_added_ignored_file_metadata_is_included() {
    let fixture = Fixture::new();
    assert!(fixture.repo.status_should_ignore(Path::new(TRACKED_IGNORED)).unwrap());
    let before = fixture.token();
    fixture.edit_at(TRACKED_IGNORED, b"next\n", 1);
    assert_ne!(fixture.token(), before);
}

#[test]
fn untracked_creation_and_deletion_are_detected_without_directory_timestamp_noise() {
    let fixture = Fixture::new();
    let before = fixture.token();
    fixture.write("untracked.txt", b"new\n");
    assert_ne!(fixture.token(), before);
    std::fs::remove_file(fixture.directory.path().join("untracked.txt")).unwrap();
    assert_eq!(fixture.token(), before);
}

#[test]
fn external_stage_unstage_and_commit_each_change_the_token() {
    let fixture = Fixture::new();
    fixture.write(TRACKED, b"changed\n");
    let modified = fixture.token();
    fixture.stage(TRACKED);
    let staged = fixture.token();
    assert_ne!(staged, modified);
    git_engine::unstage_file(fixture.path(), TRACKED).unwrap();
    let unstaged = fixture.token();
    assert_ne!(unstaged, staged);
    fixture.stage(TRACKED);
    let before_commit = fixture.token();
    let head_before = fixture.repo.head().unwrap().target().unwrap();
    let head_after = fixture.commit("external commit");
    assert_ne!(head_before, head_after);
    assert_ne!(fixture.token(), before_commit);
}

#[test]
fn same_commit_checkout_and_non_head_reference_moves_are_detected() {
    let fixture = Fixture::new();
    let original_head = fixture.repo.head().unwrap().name().unwrap().to_string();
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch("alternate", &commit, false).unwrap();
    let before_checkout = fixture.token();
    fixture.repo.set_head("refs/heads/alternate").unwrap();
    assert_ne!(fixture.token(), before_checkout);
    fixture.repo.set_head(&original_head).unwrap();
    let before_object = fixture.token();
    let tree = commit.tree().unwrap();
    let signature = Signature::now("Change token", "token@example.test").unwrap();
    let unreferenced = fixture
        .repo
        .commit(None, &signature, &signature, "unreferenced", &tree, &[&commit])
        .unwrap();
    assert_eq!(fixture.token(), before_object);
    fixture.repo.reference("refs/heads/alternate", unreferenced, true, "external move").unwrap();
    assert_ne!(fixture.token(), before_object);
}

#[test]
fn upstream_only_configuration_changes_invalidate_branch_metadata() {
    let fixture = Fixture::new();
    let head = fixture.repo.head().unwrap();
    let oid = head.target().unwrap();
    let name = head.shorthand().unwrap();
    fixture.repo.remote("origin", "https://example.test/repository.git").unwrap();
    fixture.repo.reference("refs/remotes/origin/main", oid, false, "fixture remote").unwrap();
    let branches = git_engine::list_branches(fixture.path()).unwrap();
    assert_eq!(branches.len(), 2, "local and remote branch population");
    assert_eq!(branches.iter().find(|branch| branch.is_head).unwrap().upstream, None);
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let before = fixture.token();

    let mut branch = fixture.repo.find_branch(name, git2::BranchType::Local).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    let configured = fixture.token();
    assert_ne!(configured, before);
    assert_eq!(fixture.repo.head().unwrap().target(), Some(oid));
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
    let branches = git_engine::list_branches(fixture.path()).unwrap();
    assert_eq!(branches.len(), 2, "upstream configuration does not create refs");
    assert_eq!(
        branches.iter().find(|branch| branch.is_head).unwrap().upstream.as_deref(),
        Some("origin/main")
    );
    assert_eq!(fixture.token(), configured);

    branch.set_upstream(None).unwrap();
    assert_ne!(fixture.token(), configured);
    assert_eq!(fixture.token(), before);
}

#[test]
fn unrelated_credential_configuration_is_excluded_from_the_token() {
    let fixture = Fixture::new();
    let before = fixture.token();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("http.extraheader", "Authorization: synthetic-test-value").unwrap();
    config.set_str("credential.helper", "synthetic-test-helper").unwrap();
    assert_eq!(fixture.token(), before);
    config.set_str("http.extraheader", "Authorization: different-synthetic-test-value").unwrap();
    assert_eq!(fixture.token(), before);
}

#[test]
fn listed_worktree_creation_edits_and_removal_change_the_token() {
    let fixture = Fixture::new();
    let before = fixture.token();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.repo.branch("linked", &head, false).unwrap();
    let path = fixture.directory.path().join("worktrees/linked");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let worktree = fixture.repo.worktree("linked", &path, Some(&options)).unwrap();
    let records = git_engine::list_worktrees(fixture.path()).unwrap();
    assert_eq!(records.len(), 2, "main and linked worktree population");
    let added = fixture.token();
    assert_ne!(added, before);
    fixture.write("worktrees/linked/tracked.txt", b"linked external edit\n");
    let edited = fixture.token();
    assert_ne!(edited, added);
    assert_eq!(std::fs::read(fixture.directory.path().join(TRACKED)).unwrap(), INITIAL);
    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    worktree.prune(Some(&mut options)).unwrap();
    assert_ne!(fixture.token(), edited);
    assert_eq!(git_engine::list_worktrees(fixture.path()).unwrap().len(), 1);
}

#[test]
fn unborn_repositories_have_stable_tokens_and_detect_the_first_file() {
    let directory = tempfile::tempdir().unwrap();
    Repository::init(directory.path()).unwrap();
    let path = directory.path().to_str().unwrap();
    let before = git_engine::get_repository_change_token(path).unwrap();
    assert_eq!(git_engine::get_repository_change_token(path).unwrap(), before);
    std::fs::write(directory.path().join("first.txt"), b"first\n").unwrap();
    assert_ne!(git_engine::get_repository_change_token(path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn symlink_tokens_do_not_read_external_target_files() {
    let fixture = Fixture::new();
    let external = tempfile::tempdir().unwrap();
    let target = external.path().join("outside.txt");
    std::fs::write(&target, b"first\n").unwrap();
    std::os::unix::fs::symlink(&target, fixture.directory.path().join("link")).unwrap();
    let before = fixture.token();
    std::fs::write(&target, b"outside changed\n").unwrap();
    assert_eq!(fixture.token(), before);
    assert_eq!(std::fs::read(&target).unwrap(), b"outside changed\n");
}

#[test]
fn missing_repository_returns_a_typed_error() {
    let directory = tempfile::tempdir().unwrap();
    let error =
        git_engine::get_repository_change_token(directory.path().to_str().unwrap()).unwrap_err();
    assert!(matches!(error, shared_errors::Error::Repo { .. }));
}
