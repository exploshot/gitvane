use crate::common;

use common::{assert_success, gv_in, json_in};
use std::process::Command;

fn git_in(repository: &std::path::Path, arguments: &[&str]) -> std::process::Output {
    Command::new("git").arg("-C").arg(repository).args(arguments).output().unwrap()
}

fn config_and_tracking(repository: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    let config = git_in(repository, &["config", "--local", "--list"]);
    let tracking = git_in(repository, &["for-each-ref", "--format=%(refname)", "refs/remotes"]);
    assert!(config.status.success());
    assert!(tracking.status.success());
    (config.stdout, tracking.stdout)
}

#[test]
fn remote_add_matches_git_config_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    let arguments = ["remote", "add", "origin", "https://example.invalid/project.git"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn remote_remove_matches_git_config_tracking_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/project.git").unwrap();
        fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
    }
    let arguments = ["remote", "remove", "origin"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn remote_rename_matches_git_config_tracking_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/project.git").unwrap();
        fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
        let mut config = fixture.repo.config().unwrap();
        config.set_str("branch.main.remote", "origin").unwrap();
        config.set_str("branch.main.merge", "refs/heads/main").unwrap();
        config.set_str("remote.origin.pushurl", "https://example.invalid/push.git").unwrap();
    }
    let arguments = ["remote", "rename", "origin", "upstream"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn leading_dash_remote_names_match_git_for_add_rename_and_remove() {
    const FIRST_NAME: &str = "-origin";
    const SECOND_NAME: &str = "-upstream";
    const URL: &str = "https://example.invalid/project.git";

    let actual = common::repository();
    let stock = common::repository();
    for arguments in [
        &["remote", "add", "--", FIRST_NAME, URL][..],
        &["remote", "rename", "--", FIRST_NAME, SECOND_NAME][..],
        &["remote", "remove", "--", SECOND_NAME][..],
    ] {
        let expected = git_in(&stock.path, arguments);
        let observed = gv_in(&actual.path, arguments);
        assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
        assert_eq!(observed.status.code(), expected.status.code());
        assert_eq!(observed.stdout, expected.stdout);
        assert_eq!(observed.stderr, expected.stderr);
        assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
    }
}

#[test]
fn remote_show_strips_push_url_credentials_from_human_and_json_output() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config
        .set_str(
            "remote.origin.pushurl",
            "https://secret-user:secret-token@example.invalid/push.git",
        )
        .unwrap();

    let human = gv_in(&fixture.path, ["remote", "show", "origin"]);
    assert!(human.status.success());
    let human_text = String::from_utf8(human.stdout).unwrap();
    assert!(human_text.contains("https://example.invalid/push.git"));
    assert!(!human_text.contains("secret-user"));
    assert!(!human_text.contains("secret-token"));

    let (exit, reply) = json_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "remote.show", "remoteShow");
    let serialized = reply.to_string();
    assert!(serialized.contains("https://example.invalid/push.git"));
    assert!(!serialized.contains("secret-user"));
    assert!(!serialized.contains("secret-token"));
}
