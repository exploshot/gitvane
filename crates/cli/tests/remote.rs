mod common;

use common::{assert_failure, assert_success, gv_in, json_in};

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
