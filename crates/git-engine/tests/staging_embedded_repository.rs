use git_engine::StagePathspecWarning;
use git2::{FileMode, Oid, Repository, Signature};
use shared_errors::Error;
use std::path::Path;
use std::process::Command;

const TRACKED: &str = "tracked.txt";
const EMBEDDED: &str = "scratch/deep/checkout";
const SIBLING: &str = "scratch/deep/sibling.txt";
const OUTSIDE: &str = "outside.txt";
const INDEX_POPULATION: usize = 2;
const PATHSPEC_INDEX_POPULATION: usize = 3;

fn commit_file(repo: &Repository, path: &str) -> Oid {
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(path)).expect("stage fixture file");
    index.write().expect("write index");
    let tree = repo.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature = Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .expect("commit fixture")
}

fn fixture(path: &Path) -> (Repository, Oid) {
    let repo = Repository::init(path).expect("outer repository");
    std::fs::write(path.join(TRACKED), "before\n").expect("tracked fixture");
    commit_file(&repo, TRACKED);
    std::fs::write(path.join(TRACKED), "after\n").expect("modified tracked file");

    let nested = path.join(EMBEDDED);
    std::fs::create_dir_all(&nested).expect("nested path");
    let embedded = Repository::init(&nested).expect("embedded repository");
    std::fs::write(nested.join("inner.txt"), "inner\n").expect("embedded file");
    let head = commit_file(&embedded, "inner.txt");
    (repo, head)
}

fn index_modes(repo: &Repository) -> Vec<(Vec<u8>, u32)> {
    let mut index = repo.index().expect("index");
    index.read(true).expect("fresh index");
    index.iter().map(|entry| (entry.path, entry.mode)).collect()
}

fn pathspec_fixture(path: &Path, embedded_head: bool) -> (Repository, Option<Oid>) {
    let repo = Repository::init(path).expect("outer repository");
    std::fs::write(path.join(TRACKED), "tracked\n").expect("tracked fixture");
    commit_file(&repo, TRACKED);
    let nested = path.join(EMBEDDED);
    std::fs::create_dir_all(&nested).expect("nested path");
    std::fs::write(path.join(SIBLING), "sibling\n").expect("sibling fixture");
    std::fs::write(path.join(OUTSIDE), "outside\n").expect("outside fixture");
    let embedded = Repository::init(&nested).expect("embedded repository");
    std::fs::write(nested.join("inner.txt"), "inner\n").expect("embedded file");
    let head = embedded_head.then(|| commit_file(&embedded, "inner.txt"));
    (repo, head)
}

#[test]
fn stage_whole_repository_stages_embedded_gitlink_and_tracked_change_like_git_add() {
    let gv_dir = tempfile::tempdir().expect("gv fixture");
    let git_dir = tempfile::tempdir().expect("git fixture");
    let (gv_repo, gv_head) = fixture(gv_dir.path());
    let (git_repo, git_head) = fixture(git_dir.path());

    git_engine::stage_pathspec_with_retry(
        gv_dir.path().to_str().expect("fixture path"),
        &[".".to_owned()],
        false,
        &mut git_engine::SystemIndexLockWait,
        || Ok(()),
    )
    .expect("stage whole repository");
    let git_output = Command::new("git")
        .arg("-C")
        .arg(git_dir.path())
        .args(["add", "."])
        .output()
        .expect("git add");
    assert!(git_output.status.success(), "{}", String::from_utf8_lossy(&git_output.stderr));

    let gv_modes = index_modes(&gv_repo);
    let git_modes = index_modes(&git_repo);
    assert_eq!(gv_modes.len(), INDEX_POPULATION);
    assert_eq!(git_modes.len(), INDEX_POPULATION);
    assert_eq!(gv_modes, git_modes);
    for (repo, head) in [(&gv_repo, gv_head), (&git_repo, git_head)] {
        let mut index = repo.index().expect("index");
        index.read(true).expect("fresh index");
        let tracked = index.get_path(Path::new(TRACKED), 0).expect("tracked entry");
        assert_eq!(repo.find_blob(tracked.id).expect("tracked blob").content(), b"after\n");
        let embedded = index.get_path(Path::new(EMBEDDED), 0).expect("embedded entry");
        assert_eq!(embedded.mode, u32::from(FileMode::Commit));
        assert_eq!(embedded.id, head);
    }
}

fn assert_rejected_pathspec(repo_path: &str, pathspec: &str) {
    let error = git_engine::stage_pathspec_with_retry(
        repo_path,
        &[pathspec.to_owned()],
        false,
        &mut git_engine::SystemIndexLockWait,
        || Ok(()),
    )
    .expect_err("invalid pathspec must be rejected");
    assert!(matches!(&error, Error::Validation { .. }), "{error}");
}

#[test]
fn root_pathspec_acceptance_does_not_allow_traversal_or_dotted_components() {
    let dir = tempfile::tempdir().expect("fixture");
    Repository::init(dir.path()).expect("repository");
    let repo_path = dir.path().to_str().expect("fixture path");
    assert_rejected_pathspec(repo_path, "..");
    assert_rejected_pathspec(repo_path, "./..");
    assert_rejected_pathspec(repo_path, repo_path);
    assert_rejected_pathspec(repo_path, "scratch/./deep");
}

#[test]
fn directory_pathspecs_stage_embedded_gitlink_and_sibling_like_git_add() {
    for pathspec in ["scratch/deep", "scratch"] {
        let gv_dir = tempfile::tempdir().expect("gv fixture");
        let git_dir = tempfile::tempdir().expect("git fixture");
        let (gv_repo, gv_head) = pathspec_fixture(gv_dir.path(), true);
        let (git_repo, git_head) = pathspec_fixture(git_dir.path(), true);
        let outcome = git_engine::stage_pathspec_with_retry(
            gv_dir.path().to_str().expect("fixture path"),
            &[pathspec.to_owned()],
            false,
            &mut git_engine::SystemIndexLockWait,
            || Ok(()),
        )
        .expect("stage directory pathspec");
        let git_output = Command::new("git")
            .arg("-C")
            .arg(git_dir.path())
            .args(["add", "--", pathspec])
            .output()
            .expect("git add");
        assert!(git_output.status.success(), "{}", String::from_utf8_lossy(&git_output.stderr));

        assert_eq!(
            outcome.warnings,
            vec![StagePathspecWarning::EmbeddedRepository { path: EMBEDDED.to_owned() }]
        );
        assert_eq!(outcome.paths.len(), 2);
        assert!(outcome.paths.iter().any(|path| path == EMBEDDED));
        assert!(outcome.paths.iter().any(|path| path == SIBLING));
        let gv_modes = index_modes(&gv_repo);
        let git_modes = index_modes(&git_repo);
        assert_eq!(gv_modes.len(), PATHSPEC_INDEX_POPULATION);
        assert_eq!(git_modes.len(), PATHSPEC_INDEX_POPULATION);
        assert_eq!(gv_modes, git_modes);
        for (repo, head) in [(&gv_repo, gv_head), (&git_repo, git_head)] {
            let mut index = repo.index().expect("index");
            index.read(true).expect("fresh index");
            let embedded = index.get_path(Path::new(EMBEDDED), 0).expect("embedded entry");
            assert_eq!(embedded.mode, u32::from(FileMode::Commit));
            assert_eq!(Some(embedded.id), head);
            assert!(index.get_path(Path::new(SIBLING), 0).is_some());
            assert!(index.get_path(Path::new(OUTSIDE), 0).is_none());
        }
    }
}

#[test]
fn directory_pathspec_with_unborn_embedded_repository_returns_typed_error_like_git_add() {
    for pathspec in ["scratch/deep", "scratch"] {
        let gv_dir = tempfile::tempdir().expect("gv fixture");
        let git_dir = tempfile::tempdir().expect("git fixture");
        let (gv_repo, gv_head) = pathspec_fixture(gv_dir.path(), false);
        let (git_repo, git_head) = pathspec_fixture(git_dir.path(), false);
        assert!(gv_head.is_none());
        assert!(git_head.is_none());
        let error = git_engine::stage_pathspec_with_retry(
            gv_dir.path().to_str().expect("fixture path"),
            &[pathspec.to_owned()],
            false,
            &mut git_engine::SystemIndexLockWait,
            || Ok(()),
        )
        .expect_err("unborn embedded repository must fail");
        assert!(matches!(&error, Error::Staging { operation: "index_add_path", .. }), "{error}");
        let git_output = Command::new("git")
            .arg("-C")
            .arg(git_dir.path())
            .args(["add", "--", pathspec])
            .output()
            .expect("git add");
        assert!(!git_output.status.success());
        let gv_modes = index_modes(&gv_repo);
        let git_modes = index_modes(&git_repo);
        let head_population = gv_repo.head().expect("head").peel_to_tree().expect("tree").len();
        assert!(head_population > 0);
        assert_eq!(gv_modes.len(), head_population);
        assert_eq!(git_modes.len(), head_population);
        assert_eq!(gv_modes, git_modes);
    }
}
