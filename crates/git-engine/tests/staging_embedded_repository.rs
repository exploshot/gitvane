use git2::{Oid, Repository, Signature};
use std::path::Path;
use std::process::Command;

const TRACKED: &str = "tracked.txt";
const EMBEDDED: &str = "scratch/deep/checkout";
const GITLINK_MODE: u32 = 0o160_000;
const INDEX_POPULATION: usize = 2;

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
        assert_eq!(embedded.mode, GITLINK_MODE);
        assert_eq!(embedded.id, head);
    }
}
