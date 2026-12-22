use crate::common::commit_path;
use crate::common::{self, Fixture, TRACKED, json_in};
use std::fs;

const SOURCE_BRANCH: &str = "refs/heads/cherry-pick-source";
const AFTER_PATH: &str = "after.txt";
const TARGET_PATH: &str = "target.txt";
const PICKED_CONTENT: &str = "picked\n";
const AFTER_CONTENT: &str = "after\n";
const TARGET_CONTENT: &str = "target\n";
const FIRST_MESSAGE: &str = "first pick\n";
const SECOND_MESSAGE: &str = "second pick\n";
const TARGET_MESSAGE: &str = "target change\n";
const MINIMUM_HISTORY: usize = 4;

fn commit(fixture: &Fixture, file: &str, content: &str, message: &str) -> git2::Oid {
    commit_path(&fixture.repo, file, content, message)
}

fn sequence(conflict: bool) -> (Fixture, [git2::Oid; 2], git2::Oid) {
    let fixture = common::repository();
    test_support::configure_identity(&fixture.repo, common::AUTHOR, common::EMAIL);
    let mut config = fixture.repo.config().unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
    config.set_str("core.editor", "true").unwrap();
    let target_ref = fixture.repo.head().unwrap().name().unwrap().to_owned();
    fixture.repo.reference(SOURCE_BRANCH, fixture.head, false, "fixture").unwrap();
    fixture.repo.set_head(SOURCE_BRANCH).unwrap();
    let first = commit(&fixture, TRACKED, PICKED_CONTENT, FIRST_MESSAGE);
    let second = commit(&fixture, AFTER_PATH, AFTER_CONTENT, SECOND_MESSAGE);
    fixture.repo.set_head(&target_ref).unwrap();
    fixture.repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    let file = if conflict { TRACKED } else { TARGET_PATH };
    let target = commit(&fixture, file, TARGET_CONTENT, TARGET_MESSAGE);
    (fixture, [first, second], target)
}

fn history(fixture: &Fixture) -> Vec<git2::Oid> {
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    walk.set_sorting(git2::Sort::TOPOLOGICAL).unwrap();
    walk.collect::<Result<Vec<_>, _>>().unwrap()
}

#[test]
fn cherry_pick_applies_multiple_revisions_in_order_with_revert_style_json() {
    let (fixture, picks, target) = sequence(false);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[0].to_string(), &picks[1].to_string()]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "cherryPickCommits");
    let history = history(&fixture);
    assert!(history.len() >= MINIMUM_HISTORY);
    assert_eq!(reply["result"]["data"]["commit"]["commitOid"], history[0].to_string());
    assert_eq!(fixture.repo.find_commit(history[0]).unwrap().message().unwrap(), SECOND_MESSAGE);
    assert_eq!(fixture.repo.find_commit(history[1]).unwrap().message().unwrap(), FIRST_MESSAGE);
    assert_eq!(history[2], target);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), PICKED_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(TARGET_PATH)).unwrap(), TARGET_CONTENT);
}

#[test]
fn cherry_pick_resolves_with_existing_conflict_command_and_continues_remaining_commits() {
    let (fixture, picks, target) = sequence(true);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[0].to_string(), &picks[1].to_string()]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply["result"]["data"]["conflict"].is_string(), "{reply}");
    assert!(git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
    let (exit, conflicts) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(exit, 0, "{conflicts}");
    let conflicts = conflicts["result"]["data"].as_array().unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts[0]["path"], TRACKED);
    let (exit, reply) = json_in(&fixture.path, ["conflicts", "resolve", TRACKED, "--theirs"]);
    assert_eq!(exit, 0, "{reply}");
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--continue"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "continueCherryPick");
    let history = history(&fixture);
    assert!(history.len() >= MINIMUM_HISTORY);
    assert_eq!(history[2], target);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), PICKED_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
    assert!(!git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
}

#[test]
fn cherry_pick_abort_restores_head_before_an_already_applied_prefix() {
    let (fixture, picks, target) = sequence(true);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[1].to_string(), &picks[0].to_string()]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply["result"]["data"]["conflict"].is_string(), "{reply}");
    assert_ne!(fixture.repo.head().unwrap().target(), Some(target));
    assert!(fixture.path.join(AFTER_PATH).exists());
    let conflicts = git_engine::get_merge_conflicts(fixture.path.to_str().unwrap()).unwrap();
    assert!(!conflicts.is_empty());
    let applied = fixture.repo.head().unwrap().target();
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--abort"]);
    assert_ne!(exit, 0, "{reply}");
    assert_eq!(reply["code"], "validation", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("--yes"), "{reply}");
    assert_eq!(fixture.repo.head().unwrap().target(), applied);
    assert!(git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--abort", "--yes"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "abortCherryPick");
    assert_eq!(reply["result"]["data"]["commitOid"], target.to_string());
    assert_eq!(fixture.repo.head().unwrap().target(), Some(target));
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), TARGET_CONTENT);
    assert!(!fixture.path.join(AFTER_PATH).exists());
    assert!(!git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
}

#[test]
fn cherry_pick_skip_applies_the_next_commit_and_preserves_ours() {
    let (fixture, picks, target) = sequence(true);
    let (exit, reply) =
        json_in(&fixture.path, ["cherry-pick", &picks[0].to_string(), &picks[1].to_string()]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply["result"]["data"]["conflict"].is_string(), "{reply}");
    assert!(git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
    let (exit, reply) = json_in(&fixture.path, ["cherry-pick", "--skip"]);
    assert_eq!(exit, 0, "{reply}");
    common::assert_success(&reply, "cherry-pick", "skipCherryPick");
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), target);
    assert_eq!(head.message().unwrap(), SECOND_MESSAGE);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), TARGET_CONTENT);
    assert_eq!(fs::read_to_string(fixture.path.join(AFTER_PATH)).unwrap(), AFTER_CONTENT);
    assert!(!git_engine::cherry_pick_in_progress(fixture.path.to_str().unwrap()).unwrap());
}
