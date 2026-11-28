use crate::common;

use common::{TRACKED, assert_failure, assert_success, gv_in, json_in};

#[test]
fn grep_finds_matches_at_revision_and_in_working_tree() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["grep", "one", "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "grep", "grep");
    let matches = reply["result"]["data"]["matches"].as_array().unwrap();
    assert!(!matches.is_empty());
    assert_eq!(matches[0]["path"], TRACKED);
    assert_eq!(matches[0]["line"], 1);
    assert_eq!(matches[0]["text"], "one");

    let human = gv_in(&fixture.path, ["grep", "one"]);
    assert_eq!(String::from_utf8(human.stdout).unwrap(), format!("{TRACKED}:1:one\n"));
}

#[test]
fn grep_pathspec_limits_the_search() {
    let fixture = common::repository();
    let (_, hit) = json_in(&fixture.path, ["grep", "one", "HEAD", "--", TRACKED]);
    assert!(!hit["result"]["data"]["matches"].as_array().unwrap().is_empty());
    let (exit, miss) = json_in(&fixture.path, ["grep", "one", "HEAD", "--", "absent.txt"]);
    assert_eq!(exit, 0);
    assert!(miss["result"]["data"]["matches"].as_array().unwrap().is_empty());
}

#[test]
fn grep_reports_unknown_revision_and_invalid_pattern() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["grep", "one", "missing-revision"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "revision_not_found", "not_found");
    assert!(!gv_in(&fixture.path, ["grep", "("]).status.success());
}
