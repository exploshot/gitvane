use std::{fs, process::Command};

use git_engine::GitEnvironmentPolicy;
use git2::{ConfigLevel, Repository};
use shared_types::{CommitIdentity, CommitRequest};

const CHILD_CASE: &str = "GITVANE_COMMIT_IDENTITY_CASE";
const TYPED_NAME: &str = "Typed Person";

fn isolated_case(case: &str) {
    let output = test_support::test_process(&test_support::sibling_test("identity_fixture_child"))
        .args(["--ignored", "--nocapture"])
        .env(CHILD_CASE, case)
        .output()
        .unwrap();
    test_support::assert_one_test_ran(&output);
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
fn caller_identity_environment_matches_stock_git() {
    isolated_case("caller");
}

#[test]
fn daemon_identity_environment_is_ignored() {
    isolated_case("scrub");
}

#[test]
fn typed_author_commits_and_amends_when_git_has_no_identity() {
    isolated_case("typed");
}

#[test]
fn configured_committer_stays_when_the_author_is_typed() {
    isolated_case("typed_over_configured");
}

fn commit_as_typed(repo: &Repository, committer: &str) {
    let path = repo.workdir().unwrap().to_str().unwrap();
    let request = CommitRequest {
        message: "typed".into(),
        author: git_engine::current_author_signature(
            TYPED_NAME.into(),
            "typed@example.test".into(),
        )
        .unwrap(),
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    test_support::write_and_stage(repo, "typed.txt", "typed\n");
    let environment = GitEnvironmentPolicy::ScrubInherited;
    for write in [git_engine::create_commit, git_engine::amend_commit] {
        write(path, &request, environment).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.author().name().unwrap(), TYPED_NAME);
        assert_eq!(head.committer().name().unwrap(), committer);
    }
}

#[test]
#[ignore = "isolated child fixture configures process-global libgit2 paths"]
fn identity_fixture_child() {
    let case = std::env::var(CHILD_CASE).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let config_root = directory.path().join("config");
    fs::create_dir(&config_root).unwrap();
    unsafe {
        for level in [ConfigLevel::System, ConfigLevel::Global, ConfigLevel::XDG] {
            git2::opts::set_search_path(level, config_root.to_str().unwrap()).unwrap();
        }
    }
    if !matches!(case.as_str(), "missing" | "typed") {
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
    let path = repo.workdir().unwrap().to_str().unwrap();
    if case.starts_with("typed") {
        unsafe { std::env::set_var("HOME", &config_root) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &config_root) };
        let committer = if case == "typed" { TYPED_NAME } else { "Global Author" };
        commit_as_typed(&repo, committer);
        assert_eq!(fs::read(repo.path().join("config")).unwrap(), config_bytes);
        return;
    }
    let result = match case.as_str() {
        "caller" | "scrub" => {
            unsafe { std::env::set_var("GIT_AUTHOR_NAME", "Caller Author") };
            unsafe { std::env::set_var("GIT_AUTHOR_EMAIL", "caller@example.test") };
            let policy = if case == "caller" {
                GitEnvironmentPolicy::HonourCaller
            } else {
                GitEnvironmentPolicy::ScrubInherited
            };
            git_engine::get_commit_identity(path, policy)
        }
        _ => git_engine::get_commit_identity(path, GitEnvironmentPolicy::ScrubInherited),
    };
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
        "caller" => {
            let stock = Command::new("git")
                .args(["var", "GIT_AUTHOR_IDENT"])
                .current_dir(repo.workdir().unwrap())
                .output()
                .unwrap();
            assert!(stock.status.success());
            let stock = String::from_utf8(stock.stdout).unwrap();
            let identity = result.unwrap().unwrap();
            assert!(stock.starts_with(&format!("{} <{}>", identity.name, identity.email)));
            assert_eq!(identity.name, "Caller Author");
        }
        "scrub" => assert_eq!(
            result.unwrap(),
            Some(CommitIdentity {
                name: "Global Author".into(),
                email: "global@example.test".into()
            })
        ),
        other => panic!("unknown fixture case: {other}"),
    }
    assert_eq!(fs::read(repo.path().join("config")).unwrap(), config_bytes);
    assert_eq!(fs::read(repo.path().join("HEAD")).unwrap(), head_bytes);
    assert!(repo.head().is_err());
}
