use clap::{error::ErrorKind, Parser};
use gitvane_cli::{Cli, Command, WorktreeCommand};
use std::{
    collections::BTreeMap, ffi::OsString, path::Path, process::Command as Process, time::SystemTime,
};

#[test]
fn clap_parses_reordered_options_and_equals_values() {
    let expected = Cli {
        command: Command::Worktree {
            command: WorktreeCommand::List { repo: "repo with spaces".into(), json: true },
        },
    };
    for arguments in [
        vec!["gv", "worktree", "list", "--repo", "repo with spaces", "--json"],
        vec!["gv", "worktree", "list", "--json", "--repo", "repo with spaces"],
        vec!["gv", "worktree", "list", "--repo=repo with spaces", "--json"],
    ] {
        assert_eq!(Cli::try_parse_from(arguments).unwrap(), expected);
    }
}

#[test]
fn clap_rejects_missing_duplicate_empty_and_unsupported_arguments() {
    let invalid = [
        vec!["gv"],
        vec!["gv", "stack", "submit"],
        vec!["gv", "worktree", "list"],
        vec!["gv", "worktree", "list", "--repo", "repo"],
        vec!["gv", "worktree", "list", "--repo", "", "--json"],
        vec!["gv", "worktree", "list", "--repo", "repo", "--force"],
        vec!["gv", "worktree", "list", "--repo", "repo", "--json", "--json"],
        vec!["gv", "worktree", "list", "--repo", "repo", "--repo", "other", "--json"],
    ];
    assert!(!invalid.is_empty());
    for arguments in invalid {
        assert!(Cli::try_parse_from(arguments).is_err());
    }
}

#[test]
fn clap_help_and_version_are_successful_display_requests() {
    assert_eq!(Cli::try_parse_from(["gv", "--help"]).unwrap_err().kind(), ErrorKind::DisplayHelp);
    assert_eq!(
        Cli::try_parse_from(["gv", "worktree", "list", "--help"]).unwrap_err().kind(),
        ErrorKind::DisplayHelp
    );
    assert_eq!(
        Cli::try_parse_from(["gv", "--version"]).unwrap_err().kind(),
        ErrorKind::DisplayVersion
    );
}

fn file_states(root: &Path) -> BTreeMap<std::path::PathBuf, (Vec<u8>, SystemTime)> {
    let mut states = BTreeMap::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            states.extend(file_states(&path));
        } else {
            let metadata = path.metadata().unwrap();
            states
                .insert(path.clone(), (std::fs::read(path).unwrap(), metadata.modified().unwrap()));
        }
    }
    states
}

#[test]
fn standalone_binary_lists_real_linked_worktree_without_changing_repository() {
    let temp = tempfile::tempdir().unwrap();
    let main_path = temp.path().join("main repository");
    let repo = git2::Repository::init(&main_path).unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("CLI fixture", "cli@example.invalid").unwrap();
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let commit = repo.find_commit(oid).unwrap();
    let branch = repo.branch("linked", &commit, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked_path = temp.path().join("linked repository");
    repo.worktree("linked", &linked_path, Some(&options)).unwrap();
    let expected_population = repo.worktrees().unwrap().len() + 1;
    assert!(expected_population > 1);
    let before = file_states(temp.path());
    assert!(!before.is_empty());
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["worktree", "list", "--repo"])
        .arg(&main_path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["operation"], "worktrees");
    let worktrees = reply["result"]["data"].as_array().unwrap();
    assert_eq!(worktrees.len(), expected_population);
    for path in [&main_path, &linked_path] {
        let canonical = path.canonicalize().unwrap();
        let item =
            worktrees.iter().find(|item| item["path"] == canonical.to_str().unwrap()).unwrap();
        assert_eq!(item["headOid"], oid.to_string());
    }
    assert_eq!(file_states(temp.path()), before);
    assert_eq!(repo.head().unwrap().target(), Some(oid));
}

#[test]
fn binary_emits_distinct_argument_and_repository_refusals() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    let cases = [
        (
            vec![OsString::from("stack"), OsString::from("submit"), OsString::from("--json")],
            "invalidArguments",
            2,
        ),
        (
            vec![
                "worktree".into(),
                "list".into(),
                "--repo".into(),
                missing.into_os_string(),
                "--json".into(),
            ],
            "repositoryReadFailed",
            1,
        ),
    ];
    assert!(!cases.is_empty());
    for (arguments, code, exit_code) in cases {
        let output = Process::new(env!("CARGO_BIN_EXE_gv")).args(arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(exit_code));
        assert!(output.stderr.is_empty());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["schemaVersion"], 1);
        assert_eq!(reply["status"], "failure");
        assert_eq!(reply["code"], code);
        assert!(!reply["message"].as_str().unwrap().is_empty());
        assert!(reply.get("result").is_none());
    }
}

#[test]
fn binary_help_version_and_human_errors_follow_clap_conventions() {
    let help = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["worktree", "list", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("--repo <DIRECTORY>"));
    assert!(text.contains("--json"));
    assert!(help.stderr.is_empty());
    let version = Process::new(env!("CARGO_BIN_EXE_gv")).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap(),
        format!("gv {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(version.stderr.is_empty());
    let invalid = Process::new(env!("CARGO_BIN_EXE_gv")).arg("unsupported").output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert!(String::from_utf8(invalid.stderr).unwrap().contains("unrecognized subcommand"));
}
