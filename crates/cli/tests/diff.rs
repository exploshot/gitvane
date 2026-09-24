mod common;

use common::{assert_failure, assert_success, gv_in, json_in, AUTHOR, EMAIL, TRACKED};
use std::path::Path;

fn stage_tracked(repo: &git2::Repository) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
}

#[test]
fn unstaged_diff_reports_the_working_tree_change() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);

    let human = gv_in(&fixture.path, ["diff"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("diff --git a/{TRACKED} b/{TRACKED}")), "{text}");
    assert!(text.contains("-one"), "{text}");
    assert!(text.contains("+two"), "{text}");
}

#[test]
fn staged_diff_reports_the_index_change_against_head() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    stage_tracked(&fixture.repo);

    let (exit, reply) = json_in(&fixture.path, ["diff", "--staged"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);

    let unstaged = json_in(&fixture.path, ["diff"]).1;
    assert_eq!(unstaged["result"]["data"].as_array().unwrap().len(), 0);
}

#[test]
fn commit_diff_compares_the_working_tree_against_the_given_commit() {
    let fixture = common::repository();
    let first_sha = fixture.head.to_string();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    stage_tracked(&fixture.repo);
    let tree = fixture.repo.find_tree(fixture.repo.index().unwrap().write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    std::fs::write(fixture.path.join(TRACKED), "three\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--commit", &first_sha]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn stat_reports_added_and_deleted_line_counts() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\nthree\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    let stats = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0]["path"], TRACKED);
    assert_eq!(stats[0]["kind"], "ready");
    assert_eq!(stats[0]["additions"], 2);
    assert_eq!(stats[0]["deletions"], 1);

    let human = gv_in(&fixture.path, ["diff", "--stat", TRACKED]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.starts_with("Diff stats\n"), "{text}");
    assert!(text.contains(TRACKED), "{text}");
}

#[test]
fn stat_without_a_path_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn single_path_diff_reports_only_that_file() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["diff", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFile");
    assert_eq!(reply["result"]["data"]["newPath"], TRACKED);
}

#[test]
fn name_only_reports_the_changed_path_without_a_patch() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--name-only"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);

    let human = gv_in(&fixture.path, ["diff", "--name-only"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(TRACKED), "{text}");
    assert!(!text.contains("@@"), "{text}");
}

#[test]
fn staged_and_commit_selectors_conflict() {
    let fixture = common::repository();
    let sha = fixture.head.to_string();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--staged", "--commit", &sha]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn staged_and_range_selectors_conflict() {
    let fixture = common::repository();
    let sha = fixture.head.to_string();
    let range = format!("{sha}..{sha}");
    let (exit, reply) = json_in(&fixture.path, ["diff", "--staged", "--range", &range]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn commit_and_range_selectors_conflict() {
    let fixture = common::repository();
    let sha = fixture.head.to_string();
    let range = format!("{sha}..{sha}");
    let (exit, reply) = json_in(&fixture.path, ["diff", "--commit", &sha, "--range", &range]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_malformed_range_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--range", "not-a-range"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn name_only_rejects_an_explicit_path_filter() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--name-only", TRACKED]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn more_than_one_explicit_path_without_stat_or_name_only_is_refused() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["diff", TRACKED, "other.txt"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}
