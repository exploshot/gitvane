use crate::common::{self, AUTHOR, EMAIL, assert_success};
use git2::{ObjectFormat, Repository};
use std::path::Path;
use std::process::{Command, Output};

const BRANCH: &str = "new-main";
const SUMMARY: &str = "first commit";
const OVERSIZED_AUTHOR_BYTES: usize = 4097;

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
fn init_preserves_options_and_logs_unborn_and_populated_repositories() {
    for (name, format, bare) in [
        (".", ObjectFormat::Sha1, false),
        ("sha1", ObjectFormat::Sha1, true),
        ("nested/repo", ObjectFormat::Sha256, false),
        ("sha256", ObjectFormat::Sha256, true),
    ] {
        let temp = tempfile::tempdir().expect("temporary directory");
        let mut args = Vec::new();
        if name != "." {
            let format_name = if format == ObjectFormat::Sha256 { "sha256" } else { "sha1" };
            args.extend([name, "--object-format", format_name, "--initial-branch", BRANCH]);
        }
        if bare {
            args.push("--bare");
        }
        let output = init(temp.path(), &args);
        assert!(output.status.success(), "{output:?}");
        let path = temp.path().join(name).canonicalize().expect("repository path");
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("reply");
        assert_eq!(reply["result"], path.to_str().expect("UTF-8 path"));
        let repo = Repository::open(&path).expect("new repository");
        assert_eq!(repo.object_format(), format);
        assert_eq!(repo.is_bare(), bare);
        if name != "." {
            assert_eq!(
                repo.find_reference("HEAD").expect("HEAD").symbolic_target().expect("target"),
                Some("refs/heads/new-main")
            );
        }
        for args in [vec!["log"], vec!["log", "--limit", "1"], vec!["log", "--graph"]] {
            let (exit, empty) = common::json_in_isolated(&path, &args);
            assert_eq!(exit, 0);
            assert_success(&empty, "log", "graphPage");
            assert_eq!(empty["result"]["data"]["nodes"], serde_json::json!([]));
            assert_eq!(empty["result"]["data"]["hasMore"], false);
            let expected = if args.contains(&"--graph") { "" } else { "No commits.\n" };
            let human = common::gv_in_isolated(&path, args);
            assert!(human.status.success(), "{human:?}");
            assert_eq!(String::from_utf8(human.stdout).expect("log text"), expected);
        }
        let invalid_author = "a".repeat(OVERSIZED_AUTHOR_BYTES);
        for populated in [false, true] {
            if populated {
                let mut index = repo.index().expect("index");
                let tree = repo.find_tree(index.write_tree().expect("write tree")).expect("tree");
                let signature = git2::Signature::now(AUTHOR, EMAIL).expect("signature");
                let oid = repo
                    .commit(Some("HEAD"), &signature, &signature, SUMMARY, &tree, &[])
                    .expect("commit");
                let (exit, reply) = common::json_in_isolated(&path, ["log"]);
                assert_eq!(exit, 0);
                assert_success(&reply, "log", "graphPage");
                let nodes = reply["result"]["data"]["nodes"].as_array().expect("nodes");
                assert_eq!(nodes.len(), 1);
                assert_eq!(nodes[0]["sha"], oid.to_string());
            }
            let (exit, _) = common::json_in_isolated(&path, ["log", "--author", &invalid_author]);
            assert_eq!(exit, i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT));
        }
        let config = std::fs::read(repo.path().join("config")).expect("config");
        let head = std::fs::read(repo.path().join("HEAD")).expect("HEAD");
        for bare in [false, true] {
            let mut args = vec![name, "--object-format", "sha256", "--initial-branch", "changed"];
            if bare {
                args.push("--bare");
            }
            let output = init(temp.path(), &args);
            assert_eq!(output.status.code(), Some(common::REFUSED_EXIT));
            let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("reply");
            common::assert_failure(&reply, "repository_already_exists", "refused");
            assert_eq!(std::fs::read(repo.path().join("config")).expect("config"), config);
            assert_eq!(std::fs::read(repo.path().join("HEAD")).expect("HEAD"), head);
        }
        let output = init(temp.path(), &["invalid", "--initial-branch", "refs/tags/wrong"]);
        assert_eq!(output.status.code(), Some(gitvane_cli::reply::EXIT_INVALID_INPUT.into()));
        assert!(!temp.path().join("invalid").exists());
    }
}
