mod common;

use common::{assert_failure, assert_success, json_in, TRACKED};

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
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT.as_bytes());
    assert_eq!(stash_count(&fixture), 0);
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
