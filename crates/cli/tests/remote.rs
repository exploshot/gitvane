mod common;

use common::{assert_failure, assert_success, gv_in, json_in};
use std::process::Command;

#[test]
fn no_remotes_reports_an_empty_list() {
    let fixture = common::repository();
    let expected_population = fixture.repo.remotes().unwrap().len();
    assert_eq!(expected_population, 0);
    let (exit, reply) = json_in(&fixture.path, ["remote", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "remote.list", "remotes");
    let remotes = reply["result"]["data"].as_array().unwrap();
    assert_eq!(remotes.len(), expected_population);
    let human = gv_in(&fixture.path, ["remote", "list"]);
    assert!(human.status.success());
    assert_eq!(String::from_utf8(human.stdout).unwrap(), "Remotes\nNo remotes.\n");
}

#[test]
fn configured_remotes_are_listed_sorted_by_name() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/origin.git").unwrap();
    fixture.repo.remote("upstream", "https://example.invalid/upstream.git").unwrap();
    let expected_population = fixture.repo.remotes().unwrap().len();
    assert_eq!(expected_population, 2);

    let (exit, reply) = json_in(&fixture.path, ["remote", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "remote.list", "remotes");
    let remotes = reply["result"]["data"].as_array().unwrap();
    assert_eq!(remotes.len(), expected_population);
    assert_eq!(remotes[0]["name"], "origin");
    assert_eq!(remotes[1]["name"], "upstream");

    let human = gv_in(&fixture.path, ["remote", "list"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    let origin_at = text.find("origin").unwrap();
    let upstream_at = text.find("upstream").unwrap();
    assert!(origin_at < upstream_at, "{text}");
}

#[test]
fn an_unknown_remote_subcommand_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["remote", "add"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn remote_show_matches_git_for_tracking_and_push_configuration() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    let push_path = fixture.temp.path().join("push.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    git2::Repository::init_bare(&push_path).unwrap();
    fixture.repo.reference("refs/heads/main", fixture.head, false, "fixture").unwrap();
    fixture.repo.set_head("refs/heads/main").unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("remote.origin.pushurl", push_path.to_str().unwrap()).unwrap();
    assert_ne!(remote_path, push_path);
    config.set_str("branch.main.remote", "origin").unwrap();
    config.set_str("branch.main.merge", "refs/heads/main").unwrap();
    assert_eq!(fixture.repo.remotes().unwrap().len(), 1);

    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["remote", "show", "origin"])
        .output()
        .unwrap();
    assert!(stock.status.success());
    assert!(!stock.stdout.is_empty());
    let stock_text = String::from_utf8(stock.stdout.clone()).unwrap();
    assert!(stock_text.contains(remote_path.to_str().unwrap()));
    assert!(stock_text.contains(push_path.to_str().unwrap()));
    let actual = gv_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(actual.status.code(), stock.status.code());
    assert_eq!(actual.stdout, stock.stdout);
    assert_eq!(actual.stderr, stock.stderr);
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
    assert_success(&reply, "remote.show", "remote_show");
    let serialized = reply.to_string();
    assert!(serialized.contains("https://example.invalid/push.git"));
    assert!(!serialized.contains("secret-user"));
    assert!(!serialized.contains("secret-token"));
}

#[test]
fn remote_show_missing_remote_matches_git_exit_and_error() {
    let fixture = common::repository();
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["remote", "show", "missing"])
        .output()
        .unwrap();
    assert!(!stock.status.success());
    assert!(!stock.stderr.is_empty());
    let actual = gv_in(&fixture.path, ["remote", "show", "missing"]);
    assert_eq!(actual.status.code(), stock.status.code());
    assert_eq!(actual.stdout, stock.stdout);
    assert_eq!(actual.stderr, stock.stderr);
}
