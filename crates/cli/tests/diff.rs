use crate::common;

use common::{AUTHOR, EMAIL, TRACKED, assert_failure, assert_success, gv_in, json_in};
use std::path::Path;

const ABBREV_LEN: usize = 8;
const RELEASE_TAG: &str = "v1.0";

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
    assert!(text.starts_with(" tracked.txt | 3 ++-\n"), "{text}");
    assert!(text.contains(TRACKED), "{text}");
}

#[test]
fn stat_without_a_path_reports_the_working_tree_change() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    let stats = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0]["path"], TRACKED);
    let human = gv_in(&fixture.path, ["diff", "--stat"]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains(TRACKED));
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
fn repository_root_patch_keeps_the_explicit_path_filter() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let (exit, actual) = json_in(&fixture.path, ["diff", "."]);
    assert_eq!(exit, 0);
    assert_success(&actual, "diff", "diff");
    let files = actual["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn stat_without_a_path_on_a_clean_worktree_is_empty() {
    let fixture = common::repository();
    let tracked_count = fixture.repo.index().unwrap().len();
    assert!(tracked_count > 0);
    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 0);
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
fn include_untracked_stats_cover_whole_diff_and_selected_path() {
    const UNTRACKED: &str = "new.txt";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\nnext\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat", "--include-untracked"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "diff", "diffStats");
    let stats = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), 2);
    assert!(stats.iter().any(|entry| entry["path"] == TRACKED));
    assert!(stats.iter().any(|entry| {
        entry["path"] == UNTRACKED
            && entry["kind"] == "ready"
            && entry["additions"] == 2
            && entry["deletions"] == 0
    }));

    let (filtered_exit, filtered) =
        json_in(&fixture.path, ["diff", "--stat", "--include-untracked", UNTRACKED]);
    assert_eq!(filtered_exit, 0, "{filtered}");
    assert_success(&filtered, "diff", "diffStats");
    let selected = filtered["result"]["data"].as_array().unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["path"], UNTRACKED);
    assert_eq!(selected[0]["kind"], "ready");
    assert_eq!(selected[0]["additions"], 2);

    let human = gv_in(&fixture.path, ["diff", "--stat", "--include-untracked", UNTRACKED]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains("new.txt | 2 ++"));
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
fn include_untracked_refuses_positional_revision_ranges() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join("new.txt"), "new\n").unwrap();
    for arguments in [
        ["diff", "--name-only", "--include-untracked", "HEAD..HEAD"],
        ["diff", "--stat", "--include-untracked", "HEAD..HEAD"],
    ] {
        let (exit, reply) = json_in(&fixture.path, arguments);
        assert_eq!(exit, 2, "{arguments:?}: {reply}");
        assert_failure(&reply, "validation", "invalid_input");
        assert!(reply["message"].as_str().unwrap().contains("--include-untracked"));
    }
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
fn three_dot_range_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["diff", "--range", "HEAD...HEAD"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn diff_help_describes_stat_selection() {
    let output = common::gv(["diff", "--help"]);
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("selected changes or paths"));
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
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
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
fn commit_selector_resolves_parent_expression() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    stage_tracked(&fixture.repo);
    let tree = fixture.repo.find_tree(fixture.repo.index().unwrap().write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", "--commit", "HEAD~1"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), tree.len());
    assert!(!files.is_empty());
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn commit_selector_resolves_annotated_tag_commit_expression() {
    let fixture = common::repository();
    let object = fixture.repo.find_object(fixture.head, None).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    fixture.repo.tag(RELEASE_TAG, &object, &signature, "release", false).unwrap();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();

    let revision = format!("{RELEASE_TAG}^{{commit}}");
    let (exit, reply) = json_in(&fixture.path, ["diff", "--commit", &revision]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert!(!files.is_empty());
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn clean_path_has_empty_patch_hunks_stats_and_names() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join("other.txt"), "changed\n").unwrap();
    let tracked_count = fixture.repo.index().unwrap().len();
    assert!(tracked_count > 0);
    let changed = git_engine::list_diff_files(
        fixture.path.to_str().unwrap(),
        &shared_types::DiffTarget::WorkdirToIndex,
    )
    .unwrap();
    assert!(!changed.is_empty());
    let modes = [
        (vec!["diff", TRACKED], "diff"),
        (vec!["diff", "--hunks", TRACKED], "diffHunks"),
        (vec!["diff", "--stat", TRACKED], "diffStats"),
        (vec!["diff", "--name-only", TRACKED], "diffFiles"),
    ];
    assert_eq!(modes.len(), 4);
    for (mode, operation) in modes {
        let (exit, reply) = json_in(&fixture.path, &mode);
        assert_eq!(exit, 0, "{mode:?}: {reply}");
        assert_success(&reply, "diff", operation);
        assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 0);
        let human = gv_in(&fixture.path, &mode);
        assert!(human.status.success(), "{mode:?}");
        assert!(human.stdout.is_empty(), "{mode:?}: {:?}", human.stdout);
    }
}

#[test]
fn name_only_path_filter_keeps_only_the_requested_change() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    std::fs::write(fixture.path.join("other.txt"), "new\n").unwrap();
    let changed = git_engine::list_diff_files(
        fixture.path.to_str().unwrap(),
        &shared_types::DiffTarget::WorkdirToIndex,
    )
    .unwrap();
    assert!(changed.len() > 1);
    let (exit, reply) = json_in(&fixture.path, ["diff", "--name-only", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn patch_accepts_multiple_explicit_paths() {
    const OTHER: &str = "other.txt";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(OTHER), "before\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(OTHER)).unwrap();
    index.write().unwrap();
    std::fs::write(fixture.path.join(TRACKED), "after\n").unwrap();
    std::fs::write(fixture.path.join(OTHER), "after\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", TRACKED, OTHER]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["newPath"], OTHER);
    assert_eq!(files[1]["newPath"], TRACKED);

    let human = gv_in(&fixture.path, ["diff", TRACKED, OTHER]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert_eq!(text.matches("diff --git ").count(), 2);
    for path in [OTHER, TRACKED] {
        assert!(text.contains(&format!("diff --git a/{path} b/{path}")), "{text}");
    }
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
        let digest = id.strip_prefix(&prefix).unwrap();
        assert_eq!(digest.len(), 16);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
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

#[test]
fn hunk_listing_rejects_incompatible_flags() {
    let fixture = common::repository();
    for option in ["--stat", "--name-only"] {
        let (exit, reply) = json_in(&fixture.path, ["diff", "--hunks", option]);
        assert_eq!(exit, 2);
        assert_failure(&reply, "validation", "invalid_input");
    }
}
