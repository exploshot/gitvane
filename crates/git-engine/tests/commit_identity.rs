use std::{fs, process::Command};

use git2::{ConfigLevel, Repository};
use shared_types::CommitIdentity;

const CHILD_CASE: &str = "GITVANE_COMMIT_IDENTITY_CASE";

fn isolated_case(case: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "commit_identity::identity_fixture_child", "--nocapture"])
        .env(CHILD_CASE, case)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn resolves_global_identity_without_mutating_repository_config() {
    isolated_case("global");
}

#[test]
fn repository_identity_overrides_global_identity() {
    isolated_case("local");
}

#[test]
fn missing_identity_is_explicit_and_does_not_invent_an_author() {
    isolated_case("missing");
}

#[test]
fn malformed_configured_identity_remains_a_typed_validation_failure() {
    isolated_case("invalid");
}

#[test]
#[ignore = "isolated child fixture configures process-global libgit2 paths"]
fn identity_fixture_child() {
    let case = std::env::var(CHILD_CASE).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let config_root = directory.path().join("config");
    fs::create_dir(&config_root).unwrap();
    // Only this single-test child process uses these libgit2 globals.
    unsafe {
        for level in
            [ConfigLevel::System, ConfigLevel::Global, ConfigLevel::XDG, ConfigLevel::ProgramData]
        {
            git2::opts::set_search_path(level, config_root.to_str().unwrap()).unwrap();
        }
    }
    if case != "missing" {
        fs::write(
            config_root.join(".gitconfig"),
            "[user]\nname = Global Author\nemail = global@example.test\n",
        )
        .unwrap();
    }
    let repo = Repository::init(directory.path().join("repository")).unwrap();
    if case == "local" {
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Repository Author").unwrap();
        config.set_str("user.email", "repository@example.test").unwrap();
    }
    if case == "invalid" {
        repo.config().unwrap().set_str("user.email", "contains spaces").unwrap();
    }
    let config_bytes = fs::read(repo.path().join("config")).unwrap();
    let head_bytes = fs::read(repo.path().join("HEAD")).unwrap();
    let result = git_engine::get_commit_identity(repo.workdir().unwrap().to_str().unwrap());
    match case.as_str() {
        "global" => assert_eq!(
            result.unwrap(),
            Some(CommitIdentity {
                name: "Global Author".into(),
                email: "global@example.test".into()
            })
        ),
        "local" => assert_eq!(
            result.unwrap(),
            Some(CommitIdentity {
                name: "Repository Author".into(),
                email: "repository@example.test".into()
            })
        ),
        "missing" => assert_eq!(result.unwrap(), None),
        "invalid" => assert!(matches!(result, Err(shared_errors::Error::Commit { .. }))),
        other => panic!("unknown fixture case: {other}"),
    }
    assert_eq!(fs::read(repo.path().join("config")).unwrap(), config_bytes);
    assert_eq!(fs::read(repo.path().join("HEAD")).unwrap(), head_bytes);
    assert!(repo.head().is_err());
}
