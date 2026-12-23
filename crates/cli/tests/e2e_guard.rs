use crate::common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use git2::Repository;

const GITHUB_ORIGIN: &str = "https://github.com/exploshot/gitvane.git";
const REDIRECTED_ORIGIN: &str = "https://github.com/exploshot/next-git-gui.git";
const SCRATCH_ORIGIN: &str = "https://forge.example.invalid/root/gv-e2e-critic.git";
const CHANGED_SCRATCH_ORIGIN: &str = "https://forge.example.invalid/root/gv-e2e-changed.git";
const FOREIGN_ORIGIN: &str = "https://forge.example.invalid/root/unrelated.git";
const REFUSAL_EXIT_CODE: i32 = 2;

struct Fixture {
    _source: common::Fixture,
    _scratch: tempfile::TempDir,
    root: PathBuf,
    clone: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let source = common::repository();
        source.repo.remote("origin", GITHUB_ORIGIN).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("scratch");
        std::fs::create_dir(&root).unwrap();
        let clone = root.join("clone");
        let repository = Repository::clone(source.path.to_str().unwrap(), &clone).unwrap();
        repository.remote_set_url("origin", SCRATCH_ORIGIN).unwrap();
        Self { _source: source, _scratch: scratch, root, clone }
    }

    fn source(&self) -> &Path {
        &self._source.path
    }

    fn command(&self, target: &Path) -> Command {
        let mut command = Command::new("python3");
        command
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/e2e/run-forge"))
            .args(["--scratch-root", self.root.to_str().unwrap()])
            .args(["--repo", target.to_str().unwrap()])
            .args(["--development-checkout", self.source().to_str().unwrap()])
            .env("GIT_DIR", self.source().join(".git"))
            .env("GIT_WORK_TREE", self.source());
        command
    }

    fn run(&self, target: &Path) -> Output {
        self.command(target)
            .args(["--gv", env!("CARGO_BIN_EXE_gv"), "--", "status", "--json"])
            .output()
            .unwrap()
    }

    fn set_origin(&self, url: &str) -> Output {
        self.command(&self.clone).args(["--git-remote-set-url", url]).output().unwrap()
    }
}

fn assert_refused(output: Output) {
    assert_eq!(output.status.code(), Some(REFUSAL_EXIT_CODE));
    assert!(String::from_utf8_lossy(&output.stderr).contains("e2e refusal:"));
}

#[test]
fn guarded_e2e_runs_against_a_scratch_clone() {
    let fixture = Fixture::new();
    let output = fixture.run(&fixture.clone);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "status");
}

#[test]
fn guarded_e2e_accepts_the_redirected_development_origin() {
    let fixture = Fixture::new();
    fixture._source.repo.remote_set_url("origin", REDIRECTED_ORIGIN).unwrap();
    let output = fixture.run(&fixture.clone);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn guarded_e2e_remote_change_preserves_development_config_bytes() {
    let fixture = Fixture::new();
    let config = fixture.source().join(".git/config");
    let before = std::fs::read(&config).unwrap();
    let output = fixture.set_origin(CHANGED_SCRATCH_ORIGIN);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read(&config).unwrap(), before);
    let clone = Repository::open(&fixture.clone).unwrap();
    let origin = clone.find_remote("origin").unwrap();
    assert_eq!(origin.url().unwrap(), CHANGED_SCRATCH_ORIGIN);
}

#[test]
fn guarded_e2e_refuses_all_targets_outside_the_scratch_clone() {
    let fixture = Fixture::new();
    let sibling = fixture.root.parent().unwrap().join("sibling");
    Repository::clone(fixture.source().to_str().unwrap(), &sibling).unwrap();
    let nested = fixture.clone.join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert_refused(fixture.run(fixture.source()));
    assert_refused(fixture.run(&sibling));
    assert_refused(fixture.run(&nested));
}

#[test]
fn guarded_e2e_refuses_foreign_origin_and_development_remote_drift() {
    let fixture = Fixture::new();
    let clone = Repository::open(&fixture.clone).unwrap();
    clone.remote_set_url("origin", FOREIGN_ORIGIN).unwrap();
    assert_refused(fixture.run(&fixture.clone));
    clone.remote_set_url("origin", SCRATCH_ORIGIN).unwrap();

    fixture._source.repo.remote_set_url("origin", SCRATCH_ORIGIN).unwrap();
    assert_refused(fixture.run(&fixture.clone));
    fixture._source.repo.remote_set_url("origin", GITHUB_ORIGIN).unwrap();
    fixture
        ._source
        .repo
        .config()
        .unwrap()
        .set_str("remote.origin.pushurl", SCRATCH_ORIGIN)
        .unwrap();
    assert_refused(fixture.run(&fixture.clone));
    fixture._source.repo.config().unwrap().remove("remote.origin.pushurl").unwrap();
    fixture._source.repo.remote("gitlab", SCRATCH_ORIGIN).unwrap();
    assert_refused(fixture.run(&fixture.clone));
}
