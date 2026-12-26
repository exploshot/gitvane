use crate::common;

use common::{TRACKED, assert_failure, assert_success, gv_in, json_in};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

const DIRTY_CONTENT: &str = "dirty\n";
const CLEAN_CONTENT: &str = "one\n";
const UNTRACKED_FILE: &str = "untracked.txt";
const UNTRACKED_BODY: &str = "untracked\n";
const RACY_BASE: &str = "base\n";
const RACY_EDIT: &str = "edit\n";
const RACY_SECOND: u64 = 1_700_000_000;
const INDEX_NANOSECONDS: u32 = 500_000_000;

fn configured() -> common::Fixture {
    let fixture = common::repository();
    test_support::configure_identity(&fixture.repo, common::AUTHOR, common::EMAIL);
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

fn racily_clean_fixture() -> common::Fixture {
    let fixture = configured();
    let mut config = fixture.repo.config().unwrap();
    config.set_bool("core.trustctime", false).unwrap();
    let file_time = UNIX_EPOCH + Duration::from_secs(RACY_SECOND);
    let tracked_path = fixture.path.join(TRACKED);
    std::fs::write(&tracked_path, RACY_BASE).unwrap();
    std::fs::File::open(&tracked_path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(file_time))
        .unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "racy base", &tree, &[&parent])
        .unwrap();
    drop(parent);
    drop(tree);
    let index_path = index.path().unwrap();
    let index_time = file_time + Duration::from_nanos(u64::from(INDEX_NANOSECONDS));
    std::fs::File::open(index_path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(index_time))
        .unwrap();
    drop(index);
    std::fs::write(&tracked_path, RACY_EDIT).unwrap();
    std::fs::File::open(&tracked_path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(file_time))
        .unwrap();
    assert_eq!(std::fs::metadata(&tracked_path).unwrap().modified().unwrap(), file_time);
    assert_eq!(RACY_BASE.len(), RACY_EDIT.len());
    fixture
}

fn saved_tracked_blob(fixture: &common::Fixture) -> Vec<u8> {
    let saved = fixture.repo.find_reference("refs/stash").unwrap().peel_to_commit().unwrap();
    let tree = saved.tree().unwrap();
    let entry = tree.get_path(std::path::Path::new(TRACKED)).unwrap();
    entry.to_object(&fixture.repo).unwrap().peel_to_blob().unwrap().content().to_vec()
}

#[test]
fn stash_save_captures_same_second_same_size_edit_like_stock_git() {
    let stock_fixture = racily_clean_fixture();
    let stock = Command::new("git")
        .args(["stash", "push", "-m", "racy edit"])
        .current_dir(&stock_fixture.path)
        .output()
        .unwrap();
    assert_eq!(stock.status.code(), Some(0), "{}", String::from_utf8_lossy(&stock.stderr));
    assert_eq!(stash_count(&stock_fixture), 1);
    assert_eq!(saved_tracked_blob(&stock_fixture), RACY_EDIT.as_bytes());

    let fixture = racily_clean_fixture();
    let (exit, reply) = json_in(&fixture.path, ["stash", "save", "-m", "racy edit"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stash.save", "saveStash");
    assert_eq!(stash_count(&fixture), 1);
    assert_eq!(saved_tracked_blob(&fixture), saved_tracked_blob(&stock_fixture));
    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), RACY_BASE.as_bytes());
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
fn stash_mutations_accept_numbered_refs_like_stock_git() {
    for (command, operation) in
        [("apply", "applyStash"), ("pop", "popStash"), ("drop", "dropStash")]
    {
        let stock = configured();
        let fixture = configured();
        for repository in [&stock, &fixture] {
            dirty(repository, "older\n");
            save(repository, "older");
            dirty(repository, "newer\n");
            save(repository, "newer");
            assert_eq!(stash_count(repository), 2);
        }
        let stock_result = Command::new("git")
            .args(["stash", command, "stash@{1}"])
            .current_dir(&stock.path)
            .output()
            .unwrap();
        assert!(stock_result.status.success(), "{command}: {stock_result:?}");
        let (exit, reply) = json_in(&fixture.path, ["stash", command, "stash@{1}"]);
        assert_eq!(exit, 0, "{command}: {reply}");
        assert_success(&reply, &format!("stash.{command}"), operation);
        assert_eq!(
            std::fs::read(fixture.path.join(TRACKED)).unwrap(),
            std::fs::read(stock.path.join(TRACKED)).unwrap()
        );
        assert_eq!(stash_count(&fixture), stash_count(&stock));
    }
}

fn stock_show(fixture: &common::Fixture, args: &[&str]) -> String {
    let mut command = test_support::git_command(&fixture.path);
    command.args(["stash", "show"]);
    let output = command.args(args).output().unwrap();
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
    let stock_stat = stock_show(&fixture, &["stash@{0}"]);
    let referenced_stat = gv_in(&fixture.path, ["stash", "show", "stash@{0}"]);
    assert_eq!(referenced_stat.status.code(), Some(0));
    assert_eq!(referenced_stat.stdout, stock_stat.as_bytes());
    let human_stat = gv_in(&fixture.path, ["stash", "show", "0"]);
    assert_eq!(human_stat.status.code(), Some(0));
    assert_eq!(String::from_utf8(human_stat.stdout).unwrap(), stock_stat);
    let default_stat = gv_in(&fixture.path, ["stash", "show"]);
    assert_eq!(default_stat.status.code(), Some(0));
    assert_eq!(default_stat.stdout, stock_show(&fixture, &[]).as_bytes());
    let (stat_exit, stat_reply) = json_in(&fixture.path, ["stash", "show", oid]);
    assert_eq!(stat_exit, 0);
    assert_success(&stat_reply, "stash.show", "diffStats");
    let stats = stat_reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0]["path"], TRACKED);

    let stock_patch = stock_show(&fixture, &["-p", "stash@{0}"]);
    let human_patch = gv_in(&fixture.path, ["stash", "show", "0", "-p"]);
    assert_eq!(human_patch.status.code(), Some(0));
    let patch = String::from_utf8(human_patch.stdout).unwrap();
    assert_eq!(patch, stock_patch);
    assert!(!patch.is_empty());
    assert!(patch.lines().count() >= 1);
    assert!(patch.lines().any(|line| line.starts_with("index ")));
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
fn stash_apply_and_pop_refuse_local_changes_the_stash_would_overwrite() {
    const BASE: &str = "first\nsecond\nthird\nfourth\nfifth\nsixth\nlast\n";
    const STASHED: &str = "stashed\nsecond\nthird\nfourth\nfifth\nsixth\nlast\n";
    const LOCAL: &str = "first\nsecond\nthird\nfourth\nfifth\nsixth\nlocal\n";

    for operation in ["apply", "pop"] {
        let fixture = configured();
        dirty(&fixture, BASE);
        let mut index = fixture.repo.index().unwrap();
        index.add_path(std::path::Path::new(TRACKED)).unwrap();
        index.write().unwrap();
        let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = crate::common::signature();
        let parent = fixture.repo.find_commit(fixture.head).unwrap();
        fixture
            .repo
            .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[&parent])
            .unwrap();
        drop(parent);
        drop(tree);
        drop(index);

        dirty(&fixture, STASHED);
        save(&fixture, "different content");
        let saved = fixture.repo.find_reference("refs/stash").unwrap().peel_to_commit().unwrap();
        let saved_tree = saved.tree().unwrap();
        let saved_entry = saved_tree.get_path(std::path::Path::new(TRACKED)).unwrap();
        let saved_blob = saved_entry.to_object(&fixture.repo).unwrap().peel_to_blob().unwrap();
        assert_eq!(saved_blob.content(), STASHED.as_bytes());
        dirty(&fixture, LOCAL);
        let before_status = fixture.repo.status_file(std::path::Path::new(TRACKED)).unwrap();
        assert!(before_status.contains(git2::Status::WT_MODIFIED));
        let stock = Command::new("git")
            .args(["stash", operation])
            .current_dir(&fixture.path)
            .output()
            .unwrap();
        assert_ne!(stock.status.code(), Some(0));
        assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), LOCAL.as_bytes());
        assert_eq!(stash_count(&fixture), 1);

        let (exit, reply) = json_in(&fixture.path, ["stash", operation, "0"]);
        assert_eq!(exit, 4, "{reply}");
        assert_failure(&reply, "stash_mutation_refused", "refused");
        assert!(reply["message"].as_str().unwrap().contains(TRACKED), "{reply}");
        let after_status = fixture.repo.status_file(std::path::Path::new(TRACKED)).unwrap();
        assert_eq!(after_status, before_status);
        assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), LOCAL.as_bytes());
        assert_eq!(stash_count(&fixture), 1);
    }
}

#[test]
fn stash_apply_rejects_an_untracked_collision_before_mutation() {
    let fixture = configured();
    let untracked = fixture.path.join(UNTRACKED_FILE);
    std::fs::write(&untracked, UNTRACKED_BODY).unwrap();

    let (save_exit, save_reply) =
        json_in(&fixture.path, ["stash", "save", "-m", "wip", "--include-untracked"]);
    assert_eq!(save_exit, 0, "{save_reply}");
    assert_success(&save_reply, "stash.save", "saveStash");
    assert!(!untracked.exists(), "the untracked file must be stashed away");

    std::fs::write(&untracked, "collision\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["stash", "apply", "0"]);

    assert_ne!(exit, 0);
    assert_failure(&reply, "stash_mutation_refused", "refused");
    assert!(reply["message"].as_str().unwrap().contains(UNTRACKED_FILE), "{reply}");
    assert_eq!(std::fs::read(&untracked).unwrap(), b"collision\n");
    assert_eq!(stash_count(&fixture), 1);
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
fn stash_pop_refuses_an_unknown_index_as_a_typed_refusal() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    save(&fixture, "wip");
    let (exit, reply) = json_in(&fixture.path, ["stash", "pop", "7"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "stash_mutation_refused", "refused");
    assert_eq!(stash_count(&fixture), 1);
}

#[test]
fn save_with_paths_stashes_only_those_files() {
    let fixture = configured();
    dirty(&fixture, DIRTY_CONTENT);
    std::fs::write(fixture.path.join(UNTRACKED_FILE), UNTRACKED_BODY).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["stash", "save", "--", TRACKED]);

    assert_eq!(exit, 0);
    assert_success(&reply, "stash.save", "saveStash");
    assert_eq!(std::fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), CLEAN_CONTENT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED_FILE)).unwrap(), UNTRACKED_BODY);
    assert_eq!(stash_count(&fixture), 1);
}

#[test]
fn save_with_a_folder_stashes_every_changed_file_below_it() {
    let fixture = configured();
    std::fs::create_dir_all(fixture.path.join("folder/deep")).unwrap();
    std::fs::write(fixture.path.join("folder/deep/new"), UNTRACKED_BODY).unwrap();
    dirty(&fixture, DIRTY_CONTENT);

    let (exit, reply) =
        json_in(&fixture.path, ["stash", "save", "--include-untracked", "--", "folder"]);

    assert_eq!(exit, 0);
    assert_success(&reply, "stash.save", "saveStash");
    assert!(!fixture.path.join("folder/deep/new").exists());
    assert_eq!(std::fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), DIRTY_CONTENT);
    assert_eq!(stash_count(&fixture), 1);
}

#[test]
fn a_stash_refused_for_a_marked_file_goes_through_after_unmark() {
    let fixture = configured();
    test_support::git(&fixture.path, &["update-index", "--assume-unchanged", TRACKED]);
    dirty(&fixture, DIRTY_CONTENT);
    std::fs::write(fixture.path.join(UNTRACKED_FILE), UNTRACKED_BODY).unwrap();
    let refused = gv_in(&fixture.path, ["stash", "save", "-u"]);
    assert!(!refused.status.success());

    let (exit, reply) = json_in(&fixture.path, ["stash", "unmark", TRACKED]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stash.unmark", "clearIndexMarks");
    save(&fixture, "after");

    assert_eq!(std::fs::read(fixture.path.join(TRACKED)).unwrap(), CLEAN_CONTENT.as_bytes());
}
