use crate::common;

use common::{TRACKED, assert_failure, assert_success, commit_file, gv_in, json_in};

const NESTED: &str = "dir/inner.txt";

fn matched(reply: &serde_json::Value) -> Vec<String> {
    reply["result"]["data"]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| found["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn grep_reads_revision_and_working_tree_separately() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["grep", "one", "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "grep", "grep");
    assert_eq!(matched(&reply), [TRACKED]);
    let first = &reply["result"]["data"]["matches"][0];
    assert_eq!((first["line"].clone(), first["text"].clone()), (1.into(), "one".into()));

    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let (_, working) = json_in(&fixture.path, ["grep", "two"]);
    assert_eq!(matched(&working), [TRACKED]);
    let (_, stale) = json_in(&fixture.path, ["grep", "one"]);
    assert!(matched(&stale).is_empty());
    let (_, committed) = json_in(&fixture.path, ["grep", "two", "HEAD"]);
    assert!(matched(&committed).is_empty());
    let human = gv_in(&fixture.path, ["grep", "two"]);
    assert_eq!(String::from_utf8(human.stdout).unwrap(), format!("{TRACKED}:1:two\n"));
}

#[test]
fn grep_pathspec_limits_the_search_and_ignores_the_trailing_newline() {
    let fixture = common::repository();
    commit_file(&fixture, NESTED, "one\n");
    let (_, both) = json_in(&fixture.path, ["grep", "one", "HEAD"]);
    assert_eq!(matched(&both).len(), 2);
    let (_, limited) = json_in(&fixture.path, ["grep", "one", "HEAD", "--", "dir"]);
    assert_eq!(matched(&limited), [NESTED]);
    let (_, absent) = json_in(&fixture.path, ["grep", "one", "HEAD", "--", "absent.txt"]);
    assert!(matched(&absent).is_empty());
    let (_, anchors) = json_in(&fixture.path, ["grep", "^", "HEAD", "--", TRACKED]);
    assert_eq!(matched(&anchors).len(), 1);
}

#[test]
fn grep_reports_unknown_revision_and_invalid_pattern() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["grep", "one", "missing-revision"]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "revision_not_found", "not_found");
    let (exit, reply) = json_in(&fixture.path, ["grep", "("]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}
