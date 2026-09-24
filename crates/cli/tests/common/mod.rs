#![allow(dead_code)]
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub const AUTHOR: &str = "CLI fixture";
pub const EMAIL: &str = "cli@example.invalid";
pub const TRACKED: &str = "tracked.txt";

pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub path: PathBuf,
    pub repo: git2::Repository,
    pub head: git2::Oid,
}

pub fn repository() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join(TRACKED), "one\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let head = repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    drop(tree);
    Fixture { temp, path, repo, head }
}

pub fn gv<I, S>(arguments: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_gv")).args(arguments).output().unwrap()
}

pub fn gv_in<I, S>(repository: &Path, arguments: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .output()
        .unwrap()
}

pub fn json_in<I, S>(repository: &Path, arguments: I) -> (i32, Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

pub fn assert_success(reply: &Value, command: &str, operation: &str) {
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], command);
    assert_eq!(reply["result"]["operation"], operation);
}

pub fn assert_failure(reply: &Value, code: &str, class: &str) {
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["code"], code);
    assert_eq!(reply["class"], class);
    assert!(!reply["message"].as_str().unwrap().is_empty());
    assert!(reply.get("result").is_none());
}
