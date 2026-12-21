use crate::common::{self, AUTHOR, EMAIL, assert_success};
use git2::{ObjectFormat, Repository};
use std::path::Path;
use std::process::{Command, Output};

const BRANCH: &str = "new-main";
const SUMMARY: &str = "first commit";

fn init(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(cwd)
        .env("GITVANE_DATA_DIR", cwd.join("data"))
        .args(["--json", "init"])
        .args(args)
        .output()
        .expect("gv init")
}

#[test]
fn sha256_init_logs_empty_repository_and_first_commit() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let output = init(
        temp.path(),
        &["nested/repo", "--object-format", "sha256", "--initial-branch", BRANCH],
    );
    assert!(output.status.success(), "{output:?}");
    let path = temp.path().join("nested/repo");
    let repo = Repository::open(&path).expect("new repository");
    assert_eq!(repo.object_format(), ObjectFormat::Sha256);
    assert_eq!(
        repo.find_reference("HEAD").expect("HEAD").symbolic_target().expect("target"),
        Some("refs/heads/new-main")
    );
    let (exit, empty) = common::json_in_isolated(&path, ["log"]);
    assert_eq!(exit, 0);
    assert_success(&empty, "log", "graphPage");
    assert_eq!(empty["result"]["data"]["nodes"].as_array().expect("nodes").len(), 0);
    let mut index = repo.index().expect("index");
    let tree = repo.find_tree(index.write_tree().expect("write tree")).expect("tree");
    let signature = git2::Signature::now(AUTHOR, EMAIL).expect("signature");
    let oid =
        repo.commit(Some("HEAD"), &signature, &signature, SUMMARY, &tree, &[]).expect("commit");
    let (exit, populated) = common::json_in_isolated(&path, ["log"]);
    assert_eq!(exit, 0);
    assert_success(&populated, "log", "graphPage");
    let nodes = populated["result"]["data"]["nodes"].as_array().expect("nodes");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["sha"], oid.to_string());
    assert_eq!(oid.to_string().len(), git_engine::SHA256_OID_HEX_LEN);
    let human = common::gv_in_isolated(&path, ["log"]);
    assert!(human.status.success(), "{human:?}");
    assert!(String::from_utf8(human.stdout).expect("log text").contains(SUMMARY));
}

#[test]
fn init_defaults_to_current_directory_and_sha1() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let output = init(temp.path(), &[]);
    assert!(output.status.success(), "{output:?}");
    let repo = Repository::open(temp.path()).expect("new repository");
    assert_eq!(repo.object_format(), ObjectFormat::Sha1);
    assert!(!repo.is_bare());
}

#[test]
fn init_creates_bare_repositories_in_both_object_formats() {
    let temp = tempfile::tempdir().expect("temporary directory");
    for (name, format) in [("sha1", ObjectFormat::Sha1), ("sha256", ObjectFormat::Sha256)] {
        let output = init(
            temp.path(),
            &[name, "--bare", "--object-format", name, "--initial-branch", BRANCH],
        );
        assert!(output.status.success(), "{output:?}");
        let repo = Repository::open(temp.path().join(name)).expect("bare repository");
        assert!(repo.is_bare());
        assert_eq!(repo.object_format(), format);
        assert_eq!(
            repo.find_reference("HEAD").expect("HEAD").symbolic_target().expect("target"),
            Some("refs/heads/new-main")
        );
    }
}

#[test]
fn init_refuses_existing_repositories_without_changing_them() {
    let temp = tempfile::tempdir().expect("temporary directory");
    for bare in [false, true] {
        let name = if bare { "bare" } else { "working" };
        let path = temp.path().join(name);
        let mut options = git2::RepositoryInitOptions::new();
        options.bare(bare).initial_head(BRANCH).expect("initial branch");
        let repo = Repository::init_opts(&path, &options).expect("existing repository");
        let original_config = std::fs::read(repo.path().join("config")).expect("config");
        let original_head = std::fs::read(repo.path().join("HEAD")).expect("HEAD");
        for requested_bare in [false, true] {
            let mut args = vec![name, "--object-format", "sha256", "--initial-branch", "changed"];
            if requested_bare {
                args.push("--bare");
            }
            let output = init(temp.path(), &args);
            assert_eq!(output.status.code(), Some(common::REFUSED_EXIT));
            let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("reply");
            common::assert_failure(&reply, "repository_already_exists", "refused");
            assert_eq!(std::fs::read(repo.path().join("config")).expect("config"), original_config);
            assert_eq!(std::fs::read(repo.path().join("HEAD")).expect("HEAD"), original_head);
        }
    }
}

#[test]
fn init_rejects_invalid_branch_before_creating_repository() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let output = init(temp.path(), &["repo", "--initial-branch", "refs/tags/wrong"]);
    assert_eq!(output.status.code(), Some(gitvane_cli::reply::EXIT_INVALID_INPUT.into()));
    assert!(!temp.path().join("repo").exists());
}

#[test]
fn init_rejects_unknown_object_format() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let output = init(temp.path(), &["repo", "--object-format", "sha512"]);
    assert_eq!(output.status.code(), Some(gitvane_cli::reply::EXIT_INVALID_INPUT.into()));
    assert!(!temp.path().join("repo").exists());
}

#[test]
fn log_of_an_unborn_branch_returns_an_empty_page() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let path = temp.path().join("repo");
    let repo = Repository::init(&path).expect("empty repository");
    assert!(repo.head().is_err());
    for args in [vec!["log"], vec!["log", "--limit", "1"], vec!["log", "--graph"]] {
        let (exit, reply) = common::json_in_isolated(&path, &args);
        assert_eq!(exit, 0);
        assert_success(&reply, "log", "graphPage");
        assert_eq!(reply["result"]["data"]["nodes"].as_array().expect("nodes").len(), 0);
        assert_eq!(reply["result"]["data"]["hasMore"], false);
        let expected = if args.contains(&"--graph") { "" } else { "No commits.\n" };
        let output = common::gv_in_isolated(&path, args);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).expect("log text"), expected);
    }
}

#[test]
fn init_rejects_remote_targets_before_creating_repository() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let output = init(temp.path(), &["repo", "--daemon", "controller"]);
    assert_eq!(output.status.code(), Some(gitvane_cli::reply::EXIT_INVALID_INPUT.into()));
    assert!(!temp.path().join("repo").exists());
}
