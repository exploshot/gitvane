mod common;

use common::{assert_failure, assert_success, gv_in, json_in, TRACKED};
use std::process::Command;

const DIRTY_CONTENT: &str = "dirty\n";
const CLEAN_CONTENT: &str = "one\n";

fn configured() -> common::Fixture {
    let fixture = common::repository();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    fixture
}

fn dirty(fixture: &common::Fixture, content: &str) {
    std::fs::write(fixture.path.join(TRACKED), content).unwrap();
}

fn save(fixture: &common::Fixture, message: &str) {
    let (exit, reply) = json_in(&fixture.path, ["stash", "save", "-m", message]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.save", "saveStash");
}

fn stash_count(fixture: &common::Fixture) -> usize {
    let mut repository = git2::Repository::open(&fixture.path).unwrap();
    let mut count = 0;
    repository
        .stash_foreach(|_, _, _| {
            count += 1;
            true
        })
        .unwrap();
    count
}

#[test]
fn stash_list_reports_a_population_of_saved_entries_newest_first() {
    let fixture = configured();
    dirty(&fixture, "first-change\n");
    save(&fixture, "wip1");
    dirty(&fixture, "second-change\n");
    save(&fixture, "wip2");
    assert_eq!(stash_count(&fixture), 2);

    let (exit, reply) = json_in(&fixture.path, ["stash", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.list", "stashes");
    let entries = reply["result"]["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["index"], 0);
    assert!(entries[0]["message"].as_str().unwrap().ends_with(": wip2"));
    assert_eq!(entries[1]["index"], 1);
    assert!(entries[1]["message"].as_str().unwrap().ends_with(": wip1"));
}

#[test]
fn stash_save_reverts_the_working_tree_and_records_a_reflog_entry() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    save(&fixture, "wip");
    assert_eq!(stash_count(&fixture), 1);
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), CLEAN_CONTENT.as_bytes());
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let reflog = repo.reflog("refs/stash").unwrap();
    assert_eq!(reflog.len(), 1);
}

#[test]
fn stash_apply_reapplies_the_change_without_removing_the_stash() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    save(&fixture, "wip");

    let (exit, reply) = json_in(&fixture.path, ["stash", "apply", "0"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.apply", "applyStash");
    let changed = reply["result"]["data"]["changedPaths"].as_array().unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["path"], TRACKED);
    assert_eq!(changed[0]["worktreeStatus"], "modified");
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
    assert_eq!(stash_count(&fixture), 1);
}

#[test]
fn stash_pop_reapplies_the_change_and_removes_the_stash() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    save(&fixture, "wip");

    let (exit, reply) = json_in(&fixture.path, ["stash", "pop", "0"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.pop", "popStash");
    let changed = reply["result"]["data"]["changedPaths"].as_array().unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["path"], TRACKED);
    assert_eq!(changed[0]["worktreeStatus"], "modified");
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
    assert_eq!(stash_count(&fixture), 0);
}

#[test]
fn stash_apply_reports_tracked_and_untracked_paths_in_human_and_json_output() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    std::fs::write(fixture.path.join("extra.txt"), "new\n").unwrap();
    let (save_exit, save_reply) =
        json_in(&fixture.path, ["stash", "save", "-m", "both", "--include-untracked"]);
    assert_eq!(save_exit, 0);
    assert_success(&save_reply, "stash.save", "saveStash");

    let human = gv_in(&fixture.path, ["stash", "apply", "0"]);
    assert_eq!(human.status.code(), Some(0));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(TRACKED), "{text}");
    assert!(text.contains("extra.txt"), "{text}");
    assert!(!text.contains("Stashes\n"), "{text}");
    assert_eq!(stash_count(&fixture), 1);
}

#[test]
fn stash_pop_json_reports_untracked_restoration() {
    let fixture = configured();
    std::fs::write(fixture.path.join("extra.txt"), "new\n").unwrap();
    let (save_exit, _) =
        json_in(&fixture.path, ["stash", "save", "-m", "new", "--include-untracked"]);
    assert_eq!(save_exit, 0);
    let (exit, reply) = json_in(&fixture.path, ["stash", "pop", "0"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.pop", "popStash");
    let changed = reply["result"]["data"]["changedPaths"].as_array().unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["path"], "extra.txt");
    assert_eq!(changed[0]["worktreeStatus"], "untracked");
    assert_eq!(stash_count(&fixture), 0);
}

fn stock_show(fixture: &common::Fixture, patch: bool) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(&fixture.path).args(["stash", "show"]);
    if patch {
        command.arg("-p");
    }
    let output = command.arg("stash@{0}").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn stash_show_stat_and_patch_match_stock_git_without_changing_worktree() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    std::fs::write(fixture.path.join("extra.txt"), "new\n").unwrap();
    let (save_exit, save_reply) =
        json_in(&fixture.path, ["stash", "save", "-m", "both", "--include-untracked"]);
    assert_eq!(save_exit, 0);
    let oid = save_reply["result"]["data"]["oid"].as_str().unwrap();
    let stock_stat = stock_show(&fixture, false);
    let human_stat = gv_in(&fixture.path, ["stash", "show", "0"]);
    assert_eq!(human_stat.status.code(), Some(0));
    assert_eq!(String::from_utf8(human_stat.stdout).unwrap(), stock_stat);
    let (stat_exit, stat_reply) = json_in(&fixture.path, ["stash", "show", oid]);
    assert_eq!(stat_exit, 0);
    assert_success(&stat_reply, "stash.show", "diffStats");
    let stats = stat_reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0]["path"], TRACKED);

    let stock_patch = stock_show(&fixture, true);
    let human_patch = gv_in(&fixture.path, ["stash", "show", "0", "-p"]);
    assert_eq!(human_patch.status.code(), Some(0));
    let patch = String::from_utf8(human_patch.stdout).unwrap();
    let stock_without_index = stock_patch
        .lines()
        .filter(|line| !line.starts_with("index "))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert_eq!(patch, stock_without_index);
    assert!(!patch.contains("extra.txt"));
    let (patch_exit, patch_reply) = json_in(&fixture.path, ["stash", "show", oid, "--patch"]);
    assert_eq!(patch_exit, 0);
    assert_success(&patch_reply, "stash.show", "diff");
    assert_eq!(patch_reply["result"]["data"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), CLEAN_CONTENT.as_bytes());
    assert!(!fixture.path.join("extra.txt").exists());
    assert_eq!(stash_count(&fixture), 1);
}

#[test]
fn stash_show_untracked_only_is_empty_like_stock_git() {
    let fixture = configured();
    std::fs::write(fixture.path.join("extra.txt"), "new\n").unwrap();
    let (save_exit, _) =
        json_in(&fixture.path, ["stash", "save", "-m", "new", "--include-untracked"]);
    assert_eq!(save_exit, 0);
    for args in [["stash", "show", "0"].as_slice(), ["stash", "show", "0", "-p"].as_slice()] {
        let stock = stock_show(&fixture, args.len() == 4);
        let human = gv_in(&fixture.path, args);
        assert_eq!(human.status.code(), Some(0));
        assert_eq!(human.stdout, stock.as_bytes());
        assert!(human.stdout.is_empty());
    }
    assert_eq!(stash_count(&fixture), 1);
    assert!(!fixture.path.join("extra.txt").exists());
}

#[test]
fn stash_drop_removes_the_stash_without_reapplying_it() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    save(&fixture, "wip");

    let (exit, reply) = json_in(&fixture.path, ["stash", "drop", "0"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.drop", "dropStash");
    assert_eq!(stash_count(&fixture), 0);
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), CLEAN_CONTENT.as_bytes());
}

#[test]
fn stash_save_with_include_untracked_also_stashes_new_files() {
    let fixture = configured();
    let untracked = fixture.path.join("extra.txt");
    std::fs::write(&untracked, "new\n").unwrap();
    let (exit, reply) =
        json_in(&fixture.path, ["stash", "save", "-m", "wip", "--include-untracked"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "stash.save", "saveStash");
    assert!(!untracked.exists());
    assert!(reply["result"]["data"]["untrackedParentOid"].is_string());
}

#[test]
fn stash_apply_refuses_an_unknown_index_as_a_typed_refusal() {
    let fixture = configured();
    let (exit, reply) = json_in(&fixture.path, ["stash", "apply", "0"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "stash_mutation_refused", "refused");
}

#[test]
fn stash_pop_refuses_an_unknown_index_as_a_typed_refusal() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    save(&fixture, "wip");
    let (exit, reply) = json_in(&fixture.path, ["stash", "pop", "7"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "stash_mutation_refused", "refused");
    assert_eq!(stash_count(&fixture), 1);
}
