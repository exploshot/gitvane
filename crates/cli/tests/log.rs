use crate::common;
use crate::common::commit_path as append_commit;

use common::{AUTHOR, EMAIL, TRACKED, assert_failure, assert_success, gv_in, json_in};
use gitvane_cli::commands::log;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use test_support::git as git_in;
const MERGED_HISTORY_COMMITS: usize = 4;
const RANGE_BASE_BRANCH: &str = "range-base";
const RANGE_COMMITS: usize = 2;
const CONFIGURED_ABBREV: i32 = 12;
const SIDE_DATE: &str = "1704067200 +0000";
const MAIN_DATE: &str = "1711929600 +0000";
const UTC_OF_OLDER_GIT: &str = "+00:00|";
const UTC: &str = "Z|";
const DEFAULT_LOG_HISTORY_COMMITS: usize = 51;
const PICKAXE_SHORT_SHA_CHARS: usize = 7;
const RENAMED_TRACKED: &str = "renamed.txt";
const EDITED_RENAME_HISTORY_COMMITS: usize = 3;
const PATH_LOG_LIMIT: &str = "1";
const PATH_LOG_CURSOR_PAGE_POPULATION: usize = 1;
const PATH_LOG_CURSOR_HISTORY_FLOOR: usize = 3;
const PATH_LOG_CURSOR_REJECTED_EXIT: i32 = 2;
const PATH_LOG_CURSOR_FIELD: &str = "nextCursor";
const PATH_LOG_TIME_STEP: i64 = 10;
const BROKEN_PIPE_HISTORY_COMMITS: usize = 2_048;
const PICKAXE_RENAME_CONTEXT_LINES: usize = 20;
const MORE_COMMITS: &str = "More commits exist; --json gives the cursor for --cursor.\n";

#[test]
fn path_log_filters_history_and_pages_with_json_request_echo() {
    let fixture = common::repository();
    let first = fixture.repo.find_commit(fixture.head).unwrap();
    let base_time = first.author().when().seconds();
    let changed_signature =
        git2::Signature::new(AUTHOR, EMAIL, &git2::Time::new(base_time + PATH_LOG_TIME_STEP, 0))
            .unwrap();
    let unrelated_signature = git2::Signature::new(
        AUTHOR,
        EMAIL,
        &git2::Time::new(base_time + 2 * PATH_LOG_TIME_STEP, 0),
    )
    .unwrap();
    std::fs::write(fixture.path.join(TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let changed = fixture
        .repo
        .commit(
            Some("HEAD"),
            &changed_signature,
            &changed_signature,
            "tracked change",
            &tree,
            &[&first],
        )
        .unwrap();
    drop(tree);
    std::fs::write(fixture.path.join("other.txt"), "unrelated\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("other.txt")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(changed).unwrap();
    fixture
        .repo
        .commit(
            Some("HEAD"),
            &unrelated_signature,
            &unrelated_signature,
            "unrelated change",
            &tree,
            &[&parent],
        )
        .unwrap();

    let (exit, reply) =
        json_in(&fixture.path, ["log", "--oneline", "--limit", PATH_LOG_LIMIT, "--", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "log");
    assert_eq!(reply["result"]["data"]["request"]["paths"][0], TRACKED);
    let commits = reply["result"]["data"]["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0]["sha"], changed.to_string());
    assert!(reply["result"]["data"][PATH_LOG_CURSOR_FIELD].is_object());
    let cursor = &reply["result"]["data"][PATH_LOG_CURSOR_FIELD];
    let cursor = format!(
        "{}:{}",
        cursor["snapshotId"].as_str().unwrap(),
        cursor["position"].as_str().unwrap()
    );
    let human =
        gv_in(&fixture.path, ["log", "--oneline", "--limit", PATH_LOG_LIMIT, "--", TRACKED]);
    assert!(human.status.success());
    assert_eq!(String::from_utf8(human.stderr.clone()).unwrap(), MORE_COMMITS);
    let human = String::from_utf8(human.stdout).unwrap();
    assert_eq!(human.lines().count(), commits.len());
    assert!(!human.contains("next "));
    let (exit, reply) = json_in(
        &fixture.path,
        ["log", "--oneline", "--limit", PATH_LOG_LIMIT, "--cursor", &cursor, "--", TRACKED],
    );
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "log");
    let commits = reply["result"]["data"]["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0]["sha"], fixture.head.to_string());
}

#[test]
fn path_log_cursor_rejects_foreign_repository_and_changed_history() {
    let fixture = common::repository();
    append_commit(&fixture.repo, TRACKED, "two\n", "second");
    append_commit(&fixture.repo, TRACKED, "three\n", "third");
    let population = git_log_shas(&fixture.path, &[]).len();
    assert!(population >= PATH_LOG_CURSOR_HISTORY_FLOOR);

    let (exit, first_page) =
        json_in(&fixture.path, ["log", "--limit", PATH_LOG_LIMIT, "--", TRACKED]);
    assert_eq!(exit, 0, "{first_page}");
    assert_success(&first_page, "log", "log");
    let page = &first_page["result"]["data"];
    assert_eq!(page["commits"].as_array().unwrap().len(), PATH_LOG_CURSOR_PAGE_POPULATION);
    let cursor = next_cursor(page).unwrap();

    let foreign_root = tempfile::tempdir().unwrap();
    let foreign_path = foreign_root.path().join("repository");
    let foreign = git2::Repository::clone(fixture.path.to_str().unwrap(), &foreign_path).unwrap();
    assert_eq!(foreign.head().unwrap().target(), fixture.repo.head().unwrap().target());
    let (exit, foreign) = json_in(
        &foreign_path,
        ["log", "--limit", PATH_LOG_LIMIT, "--cursor", &cursor, "--", TRACKED],
    );
    assert_eq!(exit, PATH_LOG_CURSOR_REJECTED_EXIT, "{foreign}");
    assert_failure(&foreign, "graph_cursor_rejected", "invalid_input");

    append_commit(&fixture.repo, TRACKED, "four\n", "fourth");
    let (exit, stale) = json_in(
        &fixture.path,
        ["log", "--limit", PATH_LOG_LIMIT, "--cursor", &cursor, "--", TRACKED],
    );
    assert_eq!(exit, PATH_LOG_CURSOR_REJECTED_EXIT, "{stale}");
    assert_failure(&stale, "graph_cursor_rejected", "invalid_input");
}

fn assert_pickaxe_log_matches_git(
    directory: &Path,
    flag: &str,
    git_flag: &str,
    selected_path: Option<&str>,
    expected: &[String],
    examined: usize,
) {
    let mut git_args = vec!["-M", git_flag];
    let mut gv_args = vec!["log", flag, "one"];
    if let Some(path) = selected_path {
        git_args.extend(["--", path]);
        gv_args.extend(["--path", path]);
    }
    let stock = git_log_shas(directory, &git_args);
    assert!(!stock.is_empty());
    assert_eq!(stock, expected);
    let (exit, reply) = json_in(directory, gv_args);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "historySearch");
    assert_eq!(reply["result"]["data"]["examined"], examined);
    let hits = reply["result"]["data"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), expected.len());
    assert_eq!(
        hits.iter().map(|hit| hit["sha"].as_str().unwrap()).collect::<Vec<_>>(),
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
}

#[test]
fn pickaxe_log_json_reports_matching_commits_and_path_filter() {
    let fixture = common::repository();
    let first = fixture.head.to_string();
    let (exit, reply) = json_in(&fixture.path, ["log", "-S", "one", "--path", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "historySearch");
    let hits = reply["result"]["data"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["sha"], first);
    let (exit, reply) = json_in(&fixture.path, ["log", "-G", "^one", "--path", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "historySearch");
    assert_eq!(reply["result"]["data"]["hits"].as_array().unwrap().len(), 1);
    let (exit, reply) = json_in(&fixture.path, ["log", "-S", "one", "--path", "missing.txt"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "historySearch");
    assert_eq!(reply["result"]["data"]["examined"], 1);
    assert_eq!(reply["result"]["data"]["hits"].as_array().unwrap().len(), 0);
    let human = gv_in(&fixture.path, ["log", "-S", "one", "--oneline"]);
    assert!(human.status.success());
    assert!(
        String::from_utf8(human.stdout).unwrap().starts_with(&first[..PICKAXE_SHORT_SHA_CHARS])
    );
}

#[test]
fn git_log_s_one_and_g_one_match_gv_edited_rename_path_filters() {
    let fixture = common::repository();
    let context = (0..PICKAXE_RENAME_CONTEXT_LINES)
        .map(|index| format!("context-{index}\n"))
        .collect::<String>();
    let original = format!("one\n{context}old\n");
    std::fs::write(fixture.path.join(TRACKED), &original).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = crate::common::signature();
    let root = fixture.repo.find_commit(fixture.head).unwrap();
    let baseline = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[&root])
        .unwrap();
    std::fs::rename(fixture.path.join(TRACKED), fixture.path.join(RENAMED_TRACKED)).unwrap();
    std::fs::write(fixture.path.join(RENAMED_TRACKED), original.replace("old\n", "new\n")).unwrap();
    index.remove_path(Path::new(TRACKED)).unwrap();
    index.add_path(Path::new(RENAMED_TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(baseline).unwrap();
    let changed = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent])
        .unwrap();

    for (flag, git_flag) in [("-S", "-Sone"), ("-G", "-Gone")] {
        for (filter, expected) in [
            (None, vec![fixture.head.to_string()]),
            (Some(TRACKED), vec![changed.to_string(), fixture.head.to_string()]),
            (Some(RENAMED_TRACKED), vec![changed.to_string()]),
        ] {
            assert_pickaxe_log_matches_git(
                &fixture.path,
                flag,
                git_flag,
                filter,
                &expected,
                EDITED_RENAME_HISTORY_COMMITS,
            );
        }
    }
}

#[test]
fn default_log_includes_history_beyond_the_first_page() {
    let fixture = common::repository();
    let signature = crate::common::signature();
    let mut parent = fixture.head;
    for index in 1..DEFAULT_LOG_HISTORY_COMMITS {
        let commit = fixture.repo.find_commit(parent).unwrap();
        let tree = commit.tree().unwrap();
        parent = fixture
            .repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("commit {index}"),
                &tree,
                &[&commit],
            )
            .unwrap();
    }

    let expected = git_log_shas(&fixture.path, &[]);
    assert_eq!(expected.len(), DEFAULT_LOG_HISTORY_COMMITS);
    let json = gv_in(&fixture.path, ["--json", "log"]);
    assert!(json.status.success(), "{}", String::from_utf8_lossy(&json.stderr));
    let replies = serde_json::Deserializer::from_slice(&json.stdout)
        .into_iter::<serde_json::Value>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(replies.len(), DEFAULT_LOG_HISTORY_COMMITS.div_ceil(log::DEFAULT_LIMIT as usize));
    for reply in &replies {
        assert_success(reply, "log", "graphPage");
    }
    let actual = replies
        .iter()
        .flat_map(|reply| reply["result"]["data"]["nodes"].as_array().unwrap())
        .map(|node| node["sha"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(actual, expected.iter().map(String::as_str).collect::<Vec<_>>());
    let last = &replies[replies.len() - 1]["result"]["data"];
    assert_eq!(last["hasMore"], false);
    assert!(last["nextCursor"].is_null());

    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("fixture\n"));
    assert!(!text.contains("next "));

    let oneline = gv_in(&fixture.path, ["log", "--oneline"]);
    let stock = Command::new("git")
        .current_dir(&fixture.path)
        .args(["log", "--oneline", "--no-decorate"])
        .output()
        .unwrap();
    assert!(oneline.status.success());
    assert!(stock.status.success());
    assert_eq!(oneline.stdout, stock.stdout);
}

#[test]
fn broken_stdout_pipe_exits_with_sigpipe_status_without_stderr() {
    let fixture = common::repository();
    let reference = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let mut importer = Command::new("git")
        .current_dir(&fixture.path)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = importer.stdin.take().unwrap();
    for index in 0..BROKEN_PIPE_HISTORY_COMMITS {
        writeln!(input, "commit {reference}").unwrap();
        writeln!(input, "committer {AUTHOR} <{EMAIL}> 1700000000 +0000").unwrap();
        writeln!(input, "data 24\npipe closure commit {index:04}").unwrap();
        if index == 0 {
            writeln!(input, "from {}", fixture.head).unwrap();
        }
        writeln!(input).unwrap();
    }
    drop(input);
    assert!(importer.wait().unwrap().success());

    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["log", "--oneline"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = child.stdout.take().unwrap();
    let mut first_byte = [0];
    let bytes_read = reader.read(&mut first_byte).unwrap();
    drop(reader);
    let output = child.wait_with_output().unwrap();

    assert_eq!(bytes_read, 1);
    assert_eq!(output.status.code(), Some(141));
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn append_dated_commit(
    repo: &git2::Repository,
    directory: &Path,
    contents: &str,
    message: &str,
    author: &str,
    timestamp: i64,
) -> git2::Oid {
    append_dated_path_commit(repo, directory, TRACKED, contents, message, author, timestamp)
}

fn append_dated_path_commit(
    repo: &git2::Repository,
    directory: &Path,
    path: &str,
    contents: &str,
    message: &str,
    author: &str,
    timestamp: i64,
) -> git2::Oid {
    std::fs::write(directory.join(path), contents).unwrap();
    test_support::stage(repo, path);
    let signature = git2::Signature::new(author, EMAIL, &git2::Time::new(timestamp, 0)).unwrap();
    test_support::commit_index(repo, message, &signature)
}

fn git_log_shas(directory: &Path, flags: &[&str]) -> Vec<String> {
    let output = test_support::git_command(directory)
        .arg("log")
        .arg("--format=%H")
        .args(flags)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect()
}

#[test]
fn log_author_and_date_flags_match_git_across_cursor_pages() {
    let fixture = common::repository();
    append_dated_commit(&fixture.repo, &fixture.path, "two\n", "old", "Alice", 1_700_000_000);
    append_dated_commit(&fixture.repo, &fixture.path, "three\n", "middle", "Bob", 1_710_000_000);
    append_dated_commit(&fixture.repo, &fixture.path, "four\n", "new", "Alice", 1_720_000_000);
    let filters = [
        vec!["--author=Alice"],
        vec!["--author=Ali.*"],
        vec!["--since=2024-03-01"],
        vec!["--until=2024-05-01"],
        vec!["--author=Alice", "--since=2023-12-01", "--until=2024-08-01"],
    ];
    for flags in filters {
        let expected = git_log_shas(&fixture.path, &flags);
        assert!(!expected.is_empty());
        let mut actual = Vec::new();
        let mut cursor = None;
        loop {
            let mut args = vec!["log", "--limit", "1"];
            args.extend(flags.iter().copied());
            if let Some(value) = cursor.as_deref() {
                args.extend(["--cursor", value]);
            }
            let (exit, reply) = json_in(&fixture.path, args);
            assert_eq!(exit, 0, "{reply}");
            assert_success(&reply, "log", "graphPage");
            let page = &reply["result"]["data"];
            let nodes = page["nodes"].as_array().unwrap();
            assert_eq!(nodes.len(), 1);
            actual.push(nodes[0]["sha"].as_str().unwrap().to_owned());
            cursor = page["nextCursor"].as_object().map(|value| {
                format!(
                    "{}:{}",
                    value["snapshotId"].as_str().unwrap(),
                    value["position"].as_str().unwrap()
                )
            });
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(actual, expected);
    }
}

#[test]
fn log_graph_and_oneline_escape_commit_subject_controls() {
    let fixture = common::repository();
    append_commit(&fixture.repo, TRACKED, "two\n", "subject \x1b[31mred\x1b[0m end");
    for flags in [vec!["--graph"], vec!["--oneline"], vec!["--graph", "--oneline"]] {
        let stock = test_support::git_command(&fixture.path)
            .args(["log", "--no-decorate"])
            .args(&flags)
            .output()
            .unwrap();
        assert!(stock.status.success());
        assert!(stock.stdout.contains(&b'\x1b'));
        let mut args = vec!["log"];
        args.extend(flags);
        let actual = gv_in(&fixture.path, args);
        assert!(actual.status.success());
        assert_eq!(
            actual.stdout,
            String::from_utf8(stock.stdout).unwrap().replace('\x1b', "\\u{1b}").into_bytes()
        );
    }
}

#[test]
fn filtered_log_matches_git_in_a_bare_repository() {
    let fixture = common::repository();
    append_dated_commit(&fixture.repo, &fixture.path, "two\n", "alice", "Alice", 1_700_000_000);
    append_dated_commit(&fixture.repo, &fixture.path, "three\n", "bob", "Bob", 1_710_000_000);
    let bare = fixture.temp.path().join("bare.git");
    let clone = Command::new("git")
        .args(["clone", "--bare"])
        .arg(&fixture.path)
        .arg(&bare)
        .output()
        .unwrap();
    assert!(clone.status.success(), "{}", String::from_utf8_lossy(&clone.stderr));
    let unfiltered = json_in(&bare, ["log"]);
    assert_eq!(unfiltered.0, 0, "{}", unfiltered.1);
    for flags in [vec!["--author=Alice"], vec!["--since=2024-03-01"], vec!["--until=2024-03-01"]] {
        let expected = git_log_shas(&bare, &flags);
        assert!(!expected.is_empty());
        let mut args = vec!["log"];
        args.extend(flags);
        let (exit, reply) = json_in(&bare, args);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let actual: Vec<_> = reply["result"]["data"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| node["sha"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn log_graph_matches_git_for_a_branch_and_merge() {
    let fixture = common::repository();
    test_support::configure_identity(&fixture.repo, AUTHOR, EMAIL);
    fixture.repo.config().unwrap().set_i32("core.abbrev", CONFIGURED_ABBREV).unwrap();
    let base = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    git_in(&fixture.path, &["switch", "-c", "feature"]);
    commit_file(&fixture.path, "feature.txt", "feature\n", "feature");
    git_in(&fixture.path, &["switch", &base]);
    commit_file(&fixture.path, "main.txt", "main\n", "main");
    git_in(&fixture.path, &["merge", "--no-ff", "feature", "-m", "merge"]);
    assert_eq!(git_log_shas(&fixture.path, &[]).len(), MERGED_HISTORY_COMMITS);
    for flags in [vec!["--graph"], vec!["--graph", "--oneline"]] {
        assert_git_log_text(&fixture.path, &flags);
    }
}

fn commit_file(directory: &Path, name: &str, contents: &str, message: &str) {
    std::fs::write(directory.join(name), contents).unwrap();
    git_in(directory, &["add", name]);
    git_in(directory, &["commit", "-m", message]);
}

fn commit_file_at(directory: &Path, name: &str, contents: &str, message: &str, date: &str) {
    std::fs::write(directory.join(name), contents).unwrap();
    git_in(directory, &["add", name]);
    let output = test_support::git_command(directory)
        .args(["commit", "-m", message])
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn assert_git_log_text(directory: &Path, flags: &[&str]) {
    let mut args = vec!["log"];
    args.extend_from_slice(flags);
    let actual = gv_in(directory, args);
    assert!(actual.status.success(), "{}", String::from_utf8_lossy(&actual.stderr));
    let expected = test_support::git_command(directory)
        .args(["log", "--no-decorate"])
        .args(flags)
        .output()
        .unwrap();
    assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
    let expected = String::from_utf8(expected.stdout).unwrap().replace(UTC_OF_OLDER_GIT, UTC);
    assert_eq!(String::from_utf8(actual.stdout).unwrap(), expected);
}

#[test]
fn implicit_head_log_excludes_other_branch_from_json_and_stock_text() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    git_in(&fixture.path, &["switch", "-c", "side"]);
    let side = append_commit(&fixture.repo, TRACKED, "side\n", "side only");
    git_in(&fixture.path, &["switch", &branch]);
    let head = append_commit(&fixture.repo, TRACKED, "head\n", "head only");
    let expected = git_log_shas(&fixture.path, &[]);
    assert_eq!(expected.len(), 2);
    assert!(expected.contains(&head.to_string()));
    assert!(!expected.contains(&side.to_string()));
    let (exit, reply) = json_in(&fixture.path, ["log", "--graph", "--oneline"]);
    assert_eq!(exit, 0, "{reply}");
    let actual: Vec<_> = reply["result"]["data"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["sha"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(actual, expected);
    assert_git_log_text(&fixture.path, &["--graph", "--oneline"]);
}

#[test]
fn branchy_log_pages_follow_git_skip_order_and_text() {
    let fixture = common::repository();
    test_support::configure_identity(&fixture.repo, AUTHOR, EMAIL);
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    git_in(&fixture.path, &["switch", "-c", "side"]);
    commit_file_at(&fixture.path, "side.txt", "side\n", "side", SIDE_DATE);
    git_in(&fixture.path, &["switch", &branch]);
    commit_file_at(&fixture.path, "main.txt", "main\n", "main", MAIN_DATE);
    git_in(&fixture.path, &["merge", "--no-ff", "side", "-m", "merge"]);
    assert_ne!(git_log_shas(&fixture.path, &[]), git_log_shas(&fixture.path, &["--topo-order"]));
    for flags in [vec!["--oneline"], vec!["--graph", "--oneline"]] {
        let ordering = if flags.contains(&"--graph") { vec!["--topo-order"] } else { vec![] };
        let expected = git_log_shas(&fixture.path, &ordering);
        assert_eq!(expected.len(), MERGED_HISTORY_COMMITS);
        let mut cursor = None;
        let mut actual = Vec::new();
        let mut text = String::new();
        loop {
            let mut args = vec!["log", "--limit", "1"];
            args.extend(flags.iter().copied());
            if let Some(value) = cursor.as_deref() {
                args.extend(["--cursor", value]);
            }
            let output = gv_in(&fixture.path, &args);
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let rendered = String::from_utf8(output.stdout).unwrap();
            let diagnostics = String::from_utf8(output.stderr).unwrap();
            let (exit, reply) = json_in(&fixture.path, &args);
            assert_eq!(exit, 0, "{reply}");
            let page = &reply["result"]["data"];
            let nodes = page["nodes"].as_array().unwrap();
            assert_eq!(nodes.len(), 1);
            actual.push(nodes[0]["sha"].as_str().unwrap().to_owned());
            cursor = next_cursor(page);
            text.push_str(&oneline_page_text(&rendered, &diagnostics, cursor.as_deref()));
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(actual, expected);
        assert!(!text.is_empty());
        assert_eq!(text, stock_log_text(&fixture.path, &flags), "{flags:?}");
    }
}

#[test]
fn log_cursor_rejects_changed_author_filter() {
    let fixture = common::repository();
    append_dated_commit(&fixture.repo, &fixture.path, "two\n", "second", "Alice", 1_700_000_000);
    append_dated_commit(&fixture.repo, &fixture.path, "three\n", "third", "Alice", 1_710_000_000);
    let (exit, reply) = json_in(&fixture.path, ["log", "--author=Alice", "--limit", "1"]);
    assert_eq!(exit, 0);
    let cursor = &reply["result"]["data"]["nextCursor"];
    assert!(cursor.is_object());
    let value = format!(
        "{}:{}",
        cursor["snapshotId"].as_str().unwrap(),
        cursor["position"].as_str().unwrap()
    );
    let (exit, reply) =
        json_in(&fixture.path, ["log", "--author=Bob", "--limit", "1", "--cursor", &value]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");
}

#[test]
fn log_decorates_a_tag_pointing_at_a_commit() {
    let fixture = common::repository();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.tag_lightweight("v1", commit.as_object(), false).unwrap();
    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("tag: v1"), "{text}");
}

#[test]
fn hidden_ref_log_matches_stock_git_for_positive_revisions() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, TRACKED, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let main = append_commit(&fixture.repo, TRACKED, "three\n", "main");
    let head = fixture.repo.head().unwrap().name().unwrap().to_owned();
    for refs in [
        vec![head.as_str(), "^refs/heads/old"],
        vec![head.as_str(), "refs/heads/old", "^refs/heads/old"],
    ] {
        let stock =
            test_support::git_command(&fixture.path).arg("rev-list").args(&refs).output().unwrap();
        assert!(stock.status.success());
        let expected: BTreeSet<String> =
            String::from_utf8(stock.stdout).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(expected.len(), 1);
        assert!(expected.contains(&main.to_string()));
        let mut args = vec!["log"];
        args.extend(refs);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, stock.status.code().unwrap(), "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), expected.len());
        let actual: BTreeSet<String> =
            nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()).collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn log_resolves_short_ids_and_parent_expressions() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, TRACKED, "two\n", "second");
    let short = &fixture.head.to_string()[..8];
    for revision in [short, "HEAD~1"] {
        let (exit, reply) = json_in(&fixture.path, ["log", revision]);
        assert_eq!(exit, 0);
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), fixture.repo.find_commit(fixture.head).unwrap().parent_count() + 1);
        assert!(!nodes.is_empty());
        assert_eq!(nodes[0]["sha"], fixture.head.to_string());
    }
    assert_ne!(second, fixture.head);
}

#[test]
fn json_cursor_resumes_across_cli_processes_while_text_omits_it() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, TRACKED, "two\n", "second");
    let third = append_commit(&fixture.repo, TRACKED, "three\n", "third");
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    assert_eq!(expected_shas.len(), 3);

    let human = gv_in(&fixture.path, ["log", "--limit", "1"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(!text.lines().any(|line| line.starts_with("next ")));

    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");

    let mut seen = BTreeSet::new();
    let mut pages = 0;
    let mut next = next_cursor(&reply["result"]["data"]);
    while let Some(cursor) = next {
        let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1", "--cursor", &cursor]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let page = &reply["result"]["data"];
        let nodes = page["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(seen.insert(nodes[0]["sha"].as_str().unwrap().to_owned()));
        pages += 1;
        next = next_cursor(page);
    }
    assert_eq!(pages, 2);
    assert_eq!(seen.len(), 2);
    assert!(seen.is_subset(&expected_shas));
    let first = expected_shas.difference(&seen).collect::<Vec<_>>();
    assert_eq!(first.len(), 1);
    assert!(text.contains(&first[0][..7]));
}

#[test]
fn portable_cursor_rejects_tampering_and_resumes_captured_history() {
    let fixture = common::repository();
    append_commit(&fixture.repo, TRACKED, "two\n", "second");
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1"]);
    assert_eq!(exit, 0);
    let value = &reply["result"]["data"]["nextCursor"];
    let cursor = format!(
        "{}:{}",
        value["snapshotId"].as_str().unwrap(),
        value["position"].as_str().unwrap()
    );
    let mut tampered = cursor.clone();
    tampered.pop();
    tampered.push(if cursor.ends_with('0') { '1' } else { '0' });
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &tampered]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &cursor, &branch]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    let other = common::repository();
    append_commit(&other.repo, TRACKED, "two\n", "second");
    let (exit, reply) = json_in(&other.path, ["log", "--cursor", &cursor]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    append_commit(&fixture.repo, TRACKED, "three\n", "third");
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &cursor]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    assert_eq!(reply["result"]["data"]["nodes"][0]["summary"], "fixture");
}

#[test]
fn paged_graph_and_oneline_logs_concatenate_to_the_unpaged_git_log() {
    const NEXT_LINE_PREFIX: &str = "next ";
    const ALICE: &str = "Alice";
    const BOB: &str = "Bob";
    const UNFILTERED_COMMITS: usize = 8;
    const ALICE_COMMITS: usize = 5;
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    git_in(&fixture.path, &["switch", "-c", "side"]);
    commit_file_as(&fixture.path, "side.txt", "one\n", "side one", ALICE, "1704067201 +0000");
    commit_file_as(&fixture.path, "side.txt", "two\n", "side two", ALICE, "1704067203 +0000");
    git_in(&fixture.path, &["switch", &branch]);
    commit_file_as(&fixture.path, "main.txt", "one\n", "main one", ALICE, "1704067202 +0000");
    git_as(
        &fixture.path,
        BOB,
        "1704067204 +0000",
        &["merge", "--no-ff", "side", "-m", "unmatched"],
    );
    git_in(&fixture.path, &["switch", "-c", "topic"]);
    commit_file_as(&fixture.path, "topic.txt", "one\n", "topic one", BOB, "1704067205 +0000");
    git_in(&fixture.path, &["switch", &branch]);
    commit_file_as(&fixture.path, "main.txt", "two\n", "main two", ALICE, "1704067206 +0000");
    git_as(
        &fixture.path,
        ALICE,
        "1704067207 +0000",
        &["merge", "--no-ff", "topic", "-m", "matched"],
    );
    let mut compared = 0;
    for filter in [vec![], vec!["--author=Alice"]] {
        for flags in [vec!["--graph"], vec!["--graph", "--oneline"], vec!["--oneline"]] {
            let mut selection = flags.clone();
            selection.extend(filter.iter().copied());
            let ordering: Vec<&str> =
                if flags.contains(&"--graph") { vec!["--topo-order"] } else { vec![] };
            let mut shas_flags = ordering.clone();
            shas_flags.extend(filter.iter().copied());
            let commits = git_log_shas(&fixture.path, &shas_flags).len();
            let population = if filter.is_empty() { UNFILTERED_COMMITS } else { ALICE_COMMITS };
            assert_eq!(commits, population, "{selection:?}");
            let expected = test_support::git_command(&fixture.path)
                .args(["log", "--no-decorate"])
                .args(&selection)
                .output()
                .unwrap();
            assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
            let expected = String::from_utf8(expected.stdout).unwrap();
            assert!(!expected.is_empty());
            let mut cursor: Option<String> = None;
            let mut text = String::new();
            let mut pages = 0;
            loop {
                let mut args = vec!["log", "--limit", "1"];
                args.extend(selection.iter().copied());
                if let Some(value) = cursor.as_deref() {
                    args.extend(["--cursor", value]);
                }
                let output = gv_in(&fixture.path, &args);
                assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
                let rendered = String::from_utf8(output.stdout).unwrap();
                let diagnostics = String::from_utf8(output.stderr).unwrap();
                let (exit, reply) = json_in(&fixture.path, &args);
                assert_eq!(exit, 0, "{reply}");
                cursor = next_cursor(&reply["result"]["data"]);
                assert!(!rendered.lines().any(|line| line.starts_with(NEXT_LINE_PREFIX)));
                text.push_str(&oneline_page_text(&rendered, &diagnostics, cursor.as_deref()));
                pages += 1;
                assert!(pages <= commits, "{selection:?}");
                if cursor.is_none() {
                    break;
                }
            }
            assert_eq!(pages, commits, "{selection:?}");
            assert_eq!(text, expected, "{selection:?}");
            compared += 1;
        }
    }
    assert_eq!(compared, 6);
}

fn git_as(directory: &Path, author: &str, date: &str, args: &[&str]) {
    let output = test_support::git_command(directory)
        .args(args)
        .env("GIT_AUTHOR_NAME", author)
        .env("GIT_AUTHOR_EMAIL", EMAIL)
        .env("GIT_COMMITTER_NAME", author)
        .env("GIT_COMMITTER_EMAIL", EMAIL)
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn commit_file_as(
    directory: &Path,
    name: &str,
    contents: &str,
    message: &str,
    author: &str,
    date: &str,
) {
    std::fs::write(directory.join(name), contents).unwrap();
    git_in(directory, &["add", name]);
    git_as(directory, author, date, &["commit", "-m", message]);
}

fn next_cursor(page: &serde_json::Value) -> Option<String> {
    page["nextCursor"].as_object().map(|value| {
        format!("{}:{}", value["snapshotId"].as_str().unwrap(), value["position"].as_str().unwrap())
    })
}

fn oneline_page_text(rendered: &str, diagnostics: &str, cursor: Option<&str>) -> String {
    let expected = if cursor.is_some() { MORE_COMMITS } else { "" };
    assert_eq!(diagnostics, expected);
    assert!(!rendered.lines().any(|line| line.starts_with("next ")));
    rendered.to_owned()
}

fn stock_log_text(directory: &Path, args: &[&str]) -> String {
    let stock = test_support::git_command(directory)
        .args(["log", "--no-decorate"])
        .args(args)
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    String::from_utf8(stock.stdout).unwrap()
}

#[test]
fn log_range_lists_only_commits_reachable_from_the_tip_and_not_the_base() {
    let fixture = common::repository();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(RANGE_BASE_BRANCH, &base, false).unwrap();
    common::commit_file(&fixture, TRACKED, "two\n");
    common::commit_file(&fixture, TRACKED, "three\n");
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    walk.hide_ref(&format!("refs/heads/{RANGE_BASE_BRANCH}")).unwrap();
    let expected: BTreeSet<String> = walk.map(|oid| oid.unwrap().to_string()).collect();
    assert_eq!(expected.len(), RANGE_COMMITS);
    let range = format!("{RANGE_BASE_BRANCH}..HEAD");
    let (exit, reply) = json_in(&fixture.path, ["log", &range]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    let actual: BTreeSet<String> =
        nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()).collect();
    assert_eq!(actual, expected);
}

#[test]
fn log_and_show_format_templates_match_git() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    commit_file_at(
        &fixture.path,
        "one.txt",
        "1\n",
        "feat(a): one.. two?\n\nbody\nlines",
        SIDE_DATE,
    );
    commit_file_at(&fixture.path, "two.txt", "2\n", "second", MAIN_DATE);
    let every = "--format=%H|%h|%T|%t|%P|%p|%an|%ae|%aN|%aE|%ad|%aI|%ai|%at|%as|\
                 %cn|%ce|%cd|%cI|%ci|%ct|%cs|%s|%f|%%|%x00";
    for flags in [
        vec![every],
        vec!["--pretty=format:%h %s%n%b"],
        vec!["--format=tformat:%B"],
        vec!["--pretty=oneline"],
        vec!["--format=%ad %cd", "--date=short"],
        vec!["--format=%s", "-n", "2", "--reverse"],
        vec!["--format=format:%s", "HEAD~1..HEAD"],
        vec!["--format=%s", "--", "one.txt"],
    ] {
        assert_git_log_text(&fixture.path, &flags);
    }
    for arguments in [
        ["show", "-s", "--format=%h %s%n%b", "HEAD~1"],
        ["show", "-s", "--pretty=format:%H", "HEAD"],
    ] {
        let actual = gv_in(&fixture.path, arguments);
        assert!(actual.status.success(), "{}", String::from_utf8_lossy(&actual.stderr));
        let expected = test_support::git_command(&fixture.path).args(arguments).output().unwrap();
        assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
        assert_eq!(actual.stdout, expected.stdout);
    }
    let refused = gv_in(&fixture.path, ["log", "--format=%H %G?"]);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("%G?"));
}

#[test]
fn log_decorations_are_ordered_like_git() {
    let fixture = common::repository();
    for arguments in [
        vec!["branch", "alpha"],
        vec!["branch", "zeta"],
        vec!["tag", "v1"],
        vec!["tag", "v2"],
        vec!["update-ref", "refs/remotes/origin/main", "HEAD"],
    ] {
        git_in(&fixture.path, &arguments);
    }
    let arguments = ["log", "--format=%d|%D"];
    let actual = gv_in(&fixture.path, arguments);
    assert!(actual.status.success(), "{}", String::from_utf8_lossy(&actual.stderr));
    let expected = test_support::git_command(&fixture.path).args(arguments).output().unwrap();
    assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
    assert!(String::from_utf8_lossy(&expected.stdout).contains("origin/main"));
    assert_eq!(String::from_utf8_lossy(&actual.stdout), String::from_utf8_lossy(&expected.stdout));
}

#[test]
fn path_logs_simplify_a_merge_history_like_git() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    let base = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    commit_file_at(&fixture.path, "feature.txt", "base\n", "base", SIDE_DATE);
    git_in(&fixture.path, &["switch", "-c", "feature"]);
    commit_file_at(&fixture.path, "feature.txt", "feature\n", "feature", MAIN_DATE);
    git_in(&fixture.path, &["switch", &base]);
    commit_file_at(&fixture.path, "main.txt", "main\n", "main", MAIN_DATE);
    git_in(&fixture.path, &["merge", "--no-ff", "feature", "-m", "merge"]);
    assert_eq!(git_log_shas(&fixture.path, &["--", "feature.txt"]).len(), 2);
    for flags in
        [vec!["--oneline", "--", "feature.txt"], vec!["--format=%h %s", "--", "feature.txt"]]
    {
        assert_git_log_text(&fixture.path, &flags);
    }
}
