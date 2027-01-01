use crate::common;

use common::{TRACKED, assert_failure, assert_success, gv_in, json_in};
use std::path::Path;

const ABBREV_LEN: usize = 8;
const HUNK_DIGEST_HEX_LEN: usize = 16;
const LARGE_FILES: usize = 8;
const LARGE_LINES: usize = 10_000;
const LARGE_LINE_LEN: usize = 80;

fn stage_tracked(repo: &git2::Repository) {
    test_support::stage(repo, TRACKED);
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
    let progress = String::from_utf8(human.stderr).unwrap();
    assert!(progress.is_empty(), "{progress}");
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
    let signature = crate::common::signature();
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
fn commit_diff_beyond_one_reply_reads_committed_files_from_the_trees() {
    let fixture = common::repository();
    let names: Vec<String> = (0..LARGE_FILES).map(|index| format!("large-{index}.txt")).collect();
    let content = |fill: &str| format!("{}\n", fill.repeat(LARGE_LINE_LEN)).repeat(LARGE_LINES);
    for name in &names {
        common::commit_file(&fixture, name, content("a"));
    }
    let base = fixture.repo.head().unwrap().target().unwrap().to_string();
    for name in &names {
        common::commit_file(&fixture, name, content("b"));
    }
    std::fs::write(fixture.path.join(&names[0]), content("c")).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--commit", &base]);
    assert_eq!(exit, 0);
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), names.len());
    for file in files {
        let expected = if file["newPath"] == *names[0] { "treeToWorkdir" } else { "treeToTree" };
        assert_eq!(file["context"]["target"]["kind"], expected, "{}", file["newPath"]);
    }
}

#[test]
fn commit_diff_of_a_named_path_keeps_the_rename_into_a_staged_file() {
    let fixture = common::repository();
    let base = fixture.repo.head().unwrap().target().unwrap().to_string();
    let content = std::fs::read(fixture.path.join(TRACKED)).unwrap();
    std::fs::remove_file(fixture.path.join(TRACKED)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(std::path::Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    test_support::commit_index(&fixture.repo, "delete", &common::signature());
    std::fs::write(fixture.path.join("moved.txt"), content).unwrap();
    index.add_path(std::path::Path::new("moved.txt")).unwrap();
    index.write().unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--commit", &base, "--", TRACKED]);

    assert_eq!(exit, 0, "{reply}");
    let data = &reply["result"]["data"];
    let file = data.get(0).unwrap_or(data);
    assert_eq!(file["newPath"], "moved.txt", "{reply}");
    assert_eq!(file["context"]["target"]["kind"], "treeToWorkdir");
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
    assert!(text.starts_with(" tracked.txt | 3 ++-\n"), "{text}");
    assert!(text.contains(TRACKED), "{text}");
}

#[test]
fn repository_root_path_keeps_all_diff_stats_and_names() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let changed = git_engine::list_diff_files(
        fixture.path.to_str().unwrap(),
        &shared_types::DiffTarget::WorkdirToIndex,
    )
    .unwrap();
    let expected_count = changed.len();
    assert!(expected_count >= 1);

    for option in ["--stat", "--name-only"] {
        let expected = json_in(&fixture.path, ["diff", option]).1;
        let (exit, actual) = json_in(&fixture.path, ["diff", option, "."]);
        assert_eq!(exit, 0, "{option}: {actual}");
        assert_success(&actual, "diff", if option == "--stat" { "diffStats" } else { "diffFiles" });
        let expected_files = expected["result"]["data"].as_array().unwrap();
        let actual_files = actual["result"]["data"].as_array().unwrap();
        assert!(expected_files.len() >= expected_count);
        assert!(actual_files.len() >= expected_count);
        assert_eq!(actual_files, expected_files, "{option}");
    }
}

#[test]
fn path_with_two_dots_is_not_misclassified_as_a_revision_range() {
    let fixture = common::repository();
    let path = "name..text.txt";
    std::fs::write(fixture.path.join(path), "tracked\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    std::fs::write(fixture.path.join(path), "changed\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["diff", path]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFile");
    assert_eq!(reply["result"]["data"]["newPath"], path);
}

#[test]
fn revision_and_existing_path_ambiguity_requires_separator() {
    let fixture = common::repository();
    let path = "HEAD..HEAD";
    std::fs::write(fixture.path.join(path), "path\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    std::fs::write(fixture.path.join(path), "changed\n").unwrap();
    let ambiguous = json_in(&fixture.path, ["diff", path]);
    assert_eq!(ambiguous.0, 2);
    assert_failure(&ambiguous.1, "validation", "invalid_input");
    assert!(ambiguous.1["message"].as_str().unwrap().contains("use -- to separate paths"));

    let separated = json_in(&fixture.path, ["diff", "--", path]);
    assert_eq!(separated.0, 0);
    assert_success(&separated.1, "diff", "diffFile");
    assert_eq!(separated.1["result"]["data"]["newPath"], path);
}

#[test]
fn every_argument_after_separator_is_a_path() {
    let fixture = common::repository();
    let paths = ["HEAD", "HEAD~1"];
    let mut index = fixture.repo.index().unwrap();
    for path in paths {
        std::fs::write(fixture.path.join(path), "before\n").unwrap();
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "add revision paths", &tree, &[&parent])
        .unwrap();
    for path in paths {
        std::fs::write(fixture.path.join(path), "after\n").unwrap();
    }
    std::fs::write(fixture.path.join(TRACKED), "after\n").unwrap();

    let (exit, reply) =
        json_in(&fixture.path, ["diff", "--name-only", TRACKED, "--", "HEAD", "HEAD~1"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), paths.len() + 1);
    assert!(files.iter().any(|file| file["newPath"] == paths[0]));
    assert!(files.iter().any(|file| file["newPath"] == paths[1]));
    assert!(files.iter().any(|file| file["newPath"] == TRACKED));
}

#[test]
fn range_path_validation_uses_both_trees_after_deletion() {
    let fixture = common::repository();
    let old = fixture.head.to_string();
    std::fs::remove_file(fixture.path.join(TRACKED)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "remove tracked path", &tree, &[&parent])
        .unwrap();
    let range = format!("{old}..HEAD");

    for arguments in [
        vec!["diff", "--range", &range, "--name-only", TRACKED],
        vec!["diff", &old, "HEAD", "--name-only", TRACKED],
    ] {
        let (exit, reply) = json_in(&fixture.path, &arguments);
        assert_eq!(exit, 0, "{arguments:?}: {reply}");
        assert_success(&reply, "diff", "diffFiles");
        let files = reply["result"]["data"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["oldPath"], TRACKED);
    }
}

#[test]
fn single_path_diff_resolves_from_the_invocation_directory() {
    let fixture = common::repository();
    let nested = fixture.path.join("docs");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("nested.txt"), "nested\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("docs/nested.txt")).unwrap();
    index.write().unwrap();
    std::fs::write(nested.join("nested.txt"), "changed\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .args(["diff", "nested.txt", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "diff", "diffFile");
    assert_eq!(reply["result"]["data"]["newPath"], "docs/nested.txt");
}

#[test]
fn include_untracked_lists_tracked_and_untracked_paths_with_filters() {
    const UNTRACKED: &str = "new.txt";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--name-only", "--include-untracked"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|file| file["newPath"] == TRACKED));
    assert!(files.iter().any(|file| file["newPath"] == UNTRACKED && file["status"] == "added"));

    let (filtered_exit, filtered) =
        json_in(&fixture.path, ["diff", "--name-only", "--include-untracked", UNTRACKED]);
    assert_eq!(filtered_exit, 0, "{filtered}");
    assert_success(&filtered, "diff", "diffFiles");
    let selected = filtered["result"]["data"].as_array().unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["newPath"], UNTRACKED);

    let human = gv_in(&fixture.path, ["diff", "--name-only", "--include-untracked"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(TRACKED));
    assert!(text.contains(UNTRACKED));
}

#[test]
fn include_untracked_refuses_patch_hunks_and_outside_paths() {
    let fixture = common::repository();
    for arguments in [
        vec!["diff", "--include-untracked"],
        vec!["diff", "--hunks", "--include-untracked"],
        vec!["diff", "--staged", "--name-only", "--include-untracked"],
        vec!["diff", "--commit", "HEAD", "--stat", "--include-untracked"],
        vec!["diff", "--range", "HEAD..HEAD", "--stat", "--include-untracked"],
        vec!["diff", "--stat", "--include-untracked", "../escape"],
    ] {
        let (exit, reply) = json_in(&fixture.path, &arguments);
        assert_eq!(exit, 2, "{arguments:?}: {reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
}

#[test]
fn abbreviated_range_resolves_and_whole_range_stat_lists_every_file() {
    let fixture = common::repository();
    let added_file_count = 33;
    let mut index = fixture.repo.index().unwrap();
    for number in 0..added_file_count {
        let path = format!("added-{number}.txt");
        std::fs::write(fixture.path.join(&path), format!("line {number}\n")).unwrap();
        index.add_path(Path::new(&path)).unwrap();
    }
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let new_oid = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "added files", &tree, &[&parent])
        .unwrap();
    let expected = fixture
        .repo
        .diff_tree_to_tree(Some(&parent.tree().unwrap()), Some(&tree), None)
        .unwrap()
        .deltas()
        .count();
    assert!(expected > 32);
    let old_short = &fixture.head.to_string()[..ABBREV_LEN];
    let new_short = &new_oid.to_string()[..ABBREV_LEN];
    let range = format!("{old_short}..{new_short}");

    let (exit, reply) = json_in(&fixture.path, ["diff", "--range", &range, "--stat"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    let stats = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), expected);
    assert!(stats.iter().all(|entry| entry["kind"] == "ready"));
    assert!(stats.iter().all(|entry| entry["additions"] == 1));

    let human = gv_in(&fixture.path, ["diff", "--range", &range, "--stat"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.starts_with(" added-0.txt  | 1 +\n"), "{text}");
    for number in 0..added_file_count {
        assert!(text.contains(&format!("added-{number}.txt")), "{text}");
    }

    let (exit, reply) = json_in(&fixture.path, ["diff", "--range", &range, "--name-only"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFiles");
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), expected);

    let parent_range = "HEAD~1..HEAD";
    let (exit, reply) = json_in(&fixture.path, ["diff", "--range", parent_range, "--stat"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), expected);
}

#[test]
fn hunk_listing_has_stable_ids_in_text_and_json() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--hunks"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], "diff");
    assert_eq!(reply["result"]["operation"], "diffHunks");
    let hunks = reply["result"]["data"].as_array().unwrap();
    assert!(changed_lines > 0);
    assert_eq!(hunks.len(), changed_lines);
    for (index, hunk) in hunks.iter().enumerate() {
        let id = hunk["id"].as_str().unwrap();
        let prefix = format!("{TRACKED}:{index}:");
        let (snapshot_digest, change_digest) =
            id.strip_prefix(&prefix).unwrap().split_once('.').unwrap();
        for digest in [snapshot_digest, change_digest] {
            assert_eq!(digest.len(), HUNK_DIGEST_HEX_LEN);
            assert!(
                digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            );
        }
        assert_eq!(hunk["path"], TRACKED);
        assert_eq!(hunk["index"], index);
        assert!(hunk["header"].as_str().unwrap().starts_with("@@"));
    }
    let repeated = json_in(&fixture.path, ["diff", "--hunks"]).1;
    assert_eq!(repeated["result"], reply["result"]);
    let filtered = json_in(&fixture.path, ["diff", "--hunks", TRACKED]).1;
    assert_eq!(filtered["result"], reply["result"]);
    let human = gv_in(&fixture.path, ["diff", "--hunks"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    for hunk in hunks {
        assert!(text.contains(hunk["id"].as_str().unwrap()));
    }
}
