use crate::common;

#[cfg(unix)]
use agents::{LeaseService, SystemLeaseClock};
#[cfg(unix)]
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use common::{AUTHOR, EMAIL, TRACKED, assert_failure, assert_success, gv_in, json_in};
#[cfg(unix)]
use daemon_binding::DaemonReadBinding;
use gitvane_cli::{Failure, GlobalArgs, Target, commands::log};
#[cfg(unix)]
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
#[cfg(unix)]
use shared_types::GraphCursor;
#[cfg(unix)]
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
use shared_types::{GraphPageRequest, GraphSeedFilter};
use std::collections::{BTreeSet, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use tokio::net::UnixListener;
#[cfg(unix)]
use workspace_runtime::jobs::GitScheduler;
#[cfg(unix)]
use workspace_runtime::reads::ReadServices;
use workspace_runtime::reads::{ReadOperation, ReadResult};
#[cfg(unix)]
use workspace_runtime::repository_operation::RepositoryOperation;
#[cfg(unix)]
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const MERGED_HISTORY_COMMITS: usize = 4;
const RANGE_BASE_BRANCH: &str = "range-base";
const RANGE_COMMITS: usize = 2;
const CONFIGURED_ABBREV: i32 = 12;
const AMBIGUOUS_ABBREV: i32 = 4;
const SIDE_DATE: &str = "1704067200 +0000";
const MAIN_DATE: &str = "1711929600 +0000";
const LANE_EPOCH: i64 = 1_830_297_600;
const LANE_DAY: i64 = 86_400;
const LANE_HOUR: i64 = 3_600;
const LANE_PAGE_LIMIT: &str = "2";
const LANE_COMMITS: usize = 8;
const MIN_LANE_PAGES: usize = 3;
const LANE_FEATURE: &str = "feature";
const LANE_HIDDEN: &str = "^old";
const LANE_UNTIL: &str = "--until=2028-01-05";
const GRAPH_HIDDEN_REF_BUDGET: usize = 10_000;
const NEAR_CAP_GRAPH_HIDDEN_REFS: usize = GRAPH_HIDDEN_REF_BUDGET - 1;
#[cfg(unix)]
const LONG_REF_SEGMENT_BYTES: usize = 200;
#[cfg(unix)]
const LONG_REF_SEGMENTS: usize = 4;
#[cfg(unix)]
const LONG_REF_REPETITIONS: usize = 128;
#[cfg(unix)]
const SELECTION_DIGEST_HEX_BYTES: usize = 64;
#[cfg(unix)]
const SELECTION_CURSOR_SEPARATOR: char = '~';
#[cfg(unix)]
const LARGE_SELECTION_REFS: usize = 9_000;
#[cfg(unix)]
const REMOTE_LOG_SECRET: [u8; 32] = [83; 32];
#[cfg(unix)]
const REMOTE_LOG_GRANT: &str = "log-fixture-grant";
#[cfg(unix)]
const REMOTE_LOG_INCARNATION: &str = "log-fixture-instance";
#[cfg(unix)]
const REMOTE_LOG_PRIVATE_MODE: u32 = 0o700;
#[cfg(unix)]
const REMOTE_LOG_LEASE_CAPACITY: usize = 4;
#[cfg(unix)]
const REDUCED_REMOTE_REQUEST_BYTES: usize = shared_types::remote_protocol::MIN_FRAME_BYTES * 4;
#[cfg(unix)]
const REDUCED_REMOTE_GRAPH_PARENTS: usize = 96;
#[cfg(unix)]
const MINIMUM_REMOTE_REQUEST_BYTES: usize = shared_types::remote_protocol::MIN_FRAME_BYTES;
#[cfg(unix)]
const MINIMUM_LIMIT_REFS: usize = 32;
const DEFAULT_LOG_HISTORY_COMMITS: usize = 51;
const BROKEN_PIPE_HISTORY_COMMITS: usize = 2_048;
const LARGE_PAGE_HISTORY_COMMITS: usize = 5_001;
const LARGE_PAGE_POPULATION_FLOOR: usize = 5_000;
const LARGE_PAGE_SUMMARY_BYTES: usize = 200;
const LARGE_PAGE_LIMIT: &str = "5000";
const PICKAXE_SHORT_SHA_CHARS: usize = 7;
const RENAMED_TRACKED: &str = "renamed.txt";
const COPIED_TRACKED: &str = "copied.txt";
const RENAME_HISTORY_COMMITS: usize = 2;
const EDITED_RENAME_HISTORY_COMMITS: usize = 3;
const PICKAXE_RENAME_CONTEXT_LINES: usize = 20;
const WIDE_HISTORY_COMMITS: usize = 2;
const PICKAXE_FILE_LIMIT: usize = 1024;
const PICKAXE_UNRELATED_FILES: usize = PICKAXE_FILE_LIMIT + 1;
const PICKAXE_BLOB_MODE: i32 = 0o100644;
const PATH_LOG_LIMIT: &str = "1";
const PATH_LOG_CURSOR_PAGE_POPULATION: usize = 1;
const PATH_LOG_CURSOR_HISTORY_FLOOR: usize = 3;
const PATH_LOG_CURSOR_REJECTED_EXIT: i32 = 2;
const PATH_LOG_CURSOR_FIELD: &str = "nextCursor";
#[cfg(unix)]
const PATH_LOG_CURSOR_KIND: &str = "path-history";
const PATH_LOG_TIME_STEP: i64 = 10;
#[cfg(unix)]
const BASE64_INPUT_BLOCK_BYTES: usize = 3;
#[cfg(unix)]
const BASE64_OUTPUT_BLOCK_BYTES: usize = 4;
#[cfg(unix)]
const NEAR_BOUND_PATH_CURSOR_WINDOW_BYTES: usize =
    shared_types::remote_protocol::MIN_FRAME_BYTES * 2;
const FILTERED_PATH_HISTORY_COMMITS: usize = 2;
const FILTERED_PATH_SINCE: &str = "--since=2023-12-01";
const FILTERED_PATH_UNTIL: &str = "--until=2024-08-01";

#[test]
fn path_log_combines_graph_author_and_dates_in_text_and_json_pages() {
    let fixture = common::repository();
    let older = append_dated_commit(
        &fixture.repo,
        &fixture.path,
        "older\n",
        "older Alice",
        "Alice",
        1_704_067_200,
    );
    append_dated_commit(
        &fixture.repo,
        &fixture.path,
        "middle\n",
        "middle Bob",
        "Bob",
        1_709_251_200,
    );
    append_dated_path_commit(
        &fixture.repo,
        &fixture.path,
        "unrelated.txt",
        "unrelated\n",
        "unrelated Alice",
        "Alice",
        1_711_929_600,
    );
    let newer = append_dated_commit(
        &fixture.repo,
        &fixture.path,
        "newer\n",
        "newer Alice",
        "Alice",
        1_719_792_000,
    );
    let selection =
        ["--graph", "--oneline", "--author=Alice", FILTERED_PATH_SINCE, FILTERED_PATH_UNTIL];
    let expected = git_log_shas(
        &fixture.path,
        &[
            "--topo-order",
            "--author=Alice",
            FILTERED_PATH_SINCE,
            FILTERED_PATH_UNTIL,
            "--",
            TRACKED,
        ],
    );
    assert_eq!(expected.len(), FILTERED_PATH_HISTORY_COMMITS);
    assert_eq!(expected, vec![newer.to_string(), older.to_string()]);
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["log", "--no-decorate"])
        .args(selection)
        .args(["--", TRACKED])
        .output()
        .unwrap();
    assert!(stock.status.success());
    let mut args = vec!["log"];
    args.extend(selection);
    args.extend(["--", TRACKED]);
    let human = gv_in(&fixture.path, args);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert_eq!(human.stdout, stock.stdout);

    let mut actual = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut args = vec!["log", "--limit", PATH_LOG_LIMIT];
        args.extend(selection);
        if let Some(value) = cursor.as_deref() {
            args.extend(["--cursor", value]);
        }
        args.extend(["--", TRACKED]);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        actual.push(nodes[0]["sha"].as_str().unwrap().to_owned());
        cursor = reply["result"]["data"]["nextCursor"].as_object().map(|value| {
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
    assert_eq!(actual.len(), FILTERED_PATH_HISTORY_COMMITS);
    assert_eq!(actual, expected);
}

#[test]
fn path_log_filtered_empty_selection_distinguishes_missing_path() {
    let fixture = common::repository();
    let (exit, missing) = json_in(&fixture.path, ["log", "--author=Nobody", "--", "missing.txt"]);
    assert_eq!(exit, 4, "{missing}");
    assert_failure(&missing, "revision_file_not_found", "not_found");

    let (exit, present) = json_in(&fixture.path, ["log", "--author=Nobody", "--", TRACKED]);
    assert_eq!(exit, 0, "{present}");
    assert_success(&present, "log", "graphPage");
    assert_eq!(present["result"]["data"]["nodes"].as_array().unwrap().len(), 0);
}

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
    assert_eq!(String::from_utf8(human.stderr.clone()).unwrap(), format!("next {cursor}\n"));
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
    append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    append_commit(&fixture.repo, &fixture.path, "three\n", "third");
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

    append_commit(&fixture.repo, &fixture.path, "four\n", "fourth");
    let (exit, stale) = json_in(
        &fixture.path,
        ["log", "--limit", PATH_LOG_LIMIT, "--cursor", &cursor, "--", TRACKED],
    );
    assert_eq!(exit, PATH_LOG_CURSOR_REJECTED_EXIT, "{stale}");
    assert_failure(&stale, "graph_cursor_rejected", "invalid_input");
}

#[test]
fn path_log_reports_typed_lookup_failure_when_no_selected_revision_contains_path() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "--", "missing.txt"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "revision_file_not_found", "not_found");

    let (exit, reply) = json_in(&fixture.path, ["log", "--", "missing.txt", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "log");
    let commits = reply["result"]["data"]["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0]["sha"], fixture.head.to_string());
}

#[cfg(unix)]
#[test]
fn path_log_uses_tree_path_when_checkout_directory_is_symlinked() {
    const HISTORY_DIRECTORY: &str = "history";
    const REDIRECT_DIRECTORY: &str = "redirect";
    const HISTORY_FILE: &str = "history/tracked.txt";
    const REDIRECT_FILE: &str = "redirect/tracked.txt";

    let fixture = common::repository();
    std::fs::create_dir(fixture.path.join(HISTORY_DIRECTORY)).unwrap();
    std::fs::create_dir(fixture.path.join(REDIRECT_DIRECTORY)).unwrap();
    std::fs::write(fixture.path.join(HISTORY_FILE), "historical\n").unwrap();
    std::fs::write(fixture.path.join(REDIRECT_FILE), "other\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(HISTORY_FILE)).unwrap();
    index.add_path(Path::new(REDIRECT_FILE)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let historical = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "historical path", &tree, &[&parent])
        .unwrap();
    drop(tree);
    std::fs::remove_dir_all(fixture.path.join(HISTORY_DIRECTORY)).unwrap();
    std::os::unix::fs::symlink(REDIRECT_DIRECTORY, fixture.path.join(HISTORY_DIRECTORY)).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["log", "--", HISTORY_FILE]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "log");
    let commits = reply["result"]["data"]["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0]["sha"], historical.to_string());
    assert_eq!(commits[0]["path"], HISTORY_FILE);

    let normalized = format!("{HISTORY_DIRECTORY}/../{HISTORY_FILE}");
    let (exit, reply) = json_in(&fixture.path, ["log", "--", &normalized]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["data"]["commits"][0]["path"], HISTORY_FILE);

    for invalid in ["../outside", "/outside"] {
        let (exit, reply) = json_in(&fixture.path, ["log", "--", invalid]);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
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
fn git_log_s_one_matches_gv_pure_rename_path_filters() {
    let fixture = common::repository();
    std::fs::rename(fixture.path.join(TRACKED), fixture.path.join(RENAMED_TRACKED)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(TRACKED)).unwrap();
    index.add_path(Path::new(RENAMED_TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let renamed = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "rename", &tree, &[&parent])
        .unwrap();

    for (filter, expected) in [
        (None, vec![fixture.head.to_string()]),
        (Some(TRACKED), vec![renamed.to_string(), fixture.head.to_string()]),
        (Some(RENAMED_TRACKED), vec![renamed.to_string()]),
    ] {
        assert_pickaxe_log_matches_git(
            &fixture.path,
            "-S",
            "-Sone",
            filter,
            &expected,
            RENAME_HISTORY_COMMITS,
        );
    }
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
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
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
fn git_log_s_one_and_g_one_match_gv_deleted_source_with_two_identical_additions() {
    let fixture = common::repository();
    std::fs::remove_file(fixture.path.join(TRACKED)).unwrap();
    for added in [RENAMED_TRACKED, COPIED_TRACKED] {
        std::fs::write(fixture.path.join(added), "one\n").unwrap();
    }
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(TRACKED)).unwrap();
    for added in [RENAMED_TRACKED, COPIED_TRACKED] {
        index.add_path(Path::new(added)).unwrap();
    }
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let changed = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent])
        .unwrap();

    for (flag, git_flag) in [("-S", "-Sone"), ("-G", "-Gone")] {
        for (filter, expected) in [
            (None, vec![changed.to_string(), fixture.head.to_string()]),
            (Some(TRACKED), vec![changed.to_string(), fixture.head.to_string()]),
            (Some(RENAMED_TRACKED), vec![changed.to_string()]),
            (Some(COPIED_TRACKED), vec![changed.to_string()]),
        ] {
            assert_pickaxe_log_matches_git(
                &fixture.path,
                flag,
                git_flag,
                filter,
                &expected,
                RENAME_HISTORY_COMMITS,
            );
        }
    }
}

#[test]
fn pickaxe_log_path_filter_ignores_unrelated_deltas_beyond_file_bound() {
    let fixture = common::repository();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let base_tree = parent.tree().unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&base_tree)).unwrap();
    let changed_blob = fixture.repo.blob(b"one needle\n").unwrap();
    let unrelated_blob = fixture.repo.blob(b"unrelated\n").unwrap();
    builder.insert(TRACKED, changed_blob, PICKAXE_BLOB_MODE).unwrap();
    for index in 0..PICKAXE_UNRELATED_FILES {
        builder
            .insert(format!("unrelated-{index}.txt"), unrelated_blob, PICKAXE_BLOB_MODE)
            .unwrap();
    }
    let tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
    assert!(tree.len() > PICKAXE_FILE_LIMIT);
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let changed = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "wide change", &tree, &[&parent])
        .unwrap();

    let (exit, reply) = json_in(&fixture.path, ["log", "-S", "needle", "--path", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "historySearch");
    assert_eq!(reply["result"]["data"]["examined"], WIDE_HISTORY_COMMITS);
    let hits = reply["result"]["data"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["sha"], changed.to_string());
}

fn test_limits() -> git_engine::GraphPageLimits {
    git_engine::GraphPageLimits {
        max_parent_walk_time: None,
        ..git_engine::GraphPageLimits::default()
    }
}

#[test]
fn default_log_includes_history_beyond_the_first_page() {
    let fixture = common::repository();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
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

#[tokio::test]
async fn complete_log_emits_the_first_page_before_reading_the_rest() {
    let fixture = common::repository();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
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
    let target =
        Target::open(&GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() })
            .await
            .unwrap();
    let mut chunks = Vec::new();
    let result =
        log::stream(&target, false, git_engine::LogFilter::default(), false, Vec::new(), |text| {
            chunks.push(text.to_owned());
            Err(Failure::Local(shared_errors::Error::Validation {
                reason: "stop after first page".to_owned(),
            }))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].contains("commit 50"));
    assert!(!chunks[0].contains("fixture\n"));
    target.close().await.unwrap();
}

#[tokio::test]
async fn complete_json_log_emits_the_first_page_before_reading_the_rest() {
    let fixture = common::repository();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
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
    let target =
        Target::open(&GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() })
            .await
            .unwrap();
    let mut pages = Vec::new();
    let result = log::stream_json(
        &target,
        false,
        git_engine::LogFilter::default(),
        false,
        Vec::new(),
        |output| {
            pages.push(output.result.clone());
            Err(Failure::Local(shared_errors::Error::Validation {
                reason: "stop after first page".to_owned(),
            }))
        },
    )
    .await;
    assert!(result.is_err());
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0]["data"]["nodes"].as_array().unwrap().len(), log::DEFAULT_LIMIT as usize);
    assert_eq!(pages[0]["data"]["hasMore"], true);
    target.close().await.unwrap();
}

#[test]
fn complete_log_continues_past_the_graph_node_budget() {
    let fixture = common::repository();
    let cap = test_limits().max_nodes;
    assert!(cap > DEFAULT_LOG_HISTORY_COMMITS);
    let reference = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let mut importer = Command::new("git")
        .current_dir(&fixture.path)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = importer.stdin.take().unwrap();
    for index in 0..cap {
        writeln!(input, "commit {reference}").unwrap();
        writeln!(input, "committer {AUTHOR} <{EMAIL}> 1700000000 +0000").unwrap();
        writeln!(input, "data 1\nx").unwrap();
        if index == 0 {
            writeln!(input, "from {}", fixture.head).unwrap();
        }
        writeln!(input).unwrap();
    }
    drop(input);
    assert!(importer.wait().unwrap().success());
    let mut output = tempfile::tempfile().unwrap();
    let sink = output.try_clone().unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["log", "--oneline"])
        .stdout(Stdio::from(sink))
        .status()
        .unwrap();
    assert!(status.success());
    output.seek(SeekFrom::Start(0)).unwrap();
    let mut text = String::new();
    output.read_to_string(&mut text).unwrap();
    assert_eq!(text.lines().count(), cap + 1);
    assert!(!text.contains("truncated: node budget exhausted"));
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

#[test]
fn graph_log_near_cap_hidden_refs_reaches_renderer_on_both_cursor_pages() {
    let fixture = common::repository();
    let hidden = fixture.head;
    fixture.repo.reference("refs/heads/old", hidden, true, "old tip").unwrap();
    let first = append_commit(&fixture.repo, &fixture.path, "two\n", "first visible");
    let second = append_commit(&fixture.repo, &fixture.path, "three\n", "second visible");
    let hidden_refs =
        std::iter::repeat_n(hidden.to_string(), NEAR_CAP_GRAPH_HIDDEN_REFS).collect::<Vec<_>>();
    assert_eq!(hidden_refs.len(), NEAR_CAP_GRAPH_HIDDEN_REFS);
    let store = git_engine::GraphPageStore::new_portable(test_limits()).unwrap();
    let mut cursor = None;
    for (expected, summary) in [(second, "second visible"), (first, "first visible")] {
        let page = store
            .streamed_log_page(
                &fixture.path.to_string_lossy(),
                &GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: Some(GraphSeedFilter {
                        hidden_refs: hidden_refs.clone(),
                        solo_ref: None,
                    }),
                    cursor: cursor.clone(),
                    limit: 1,
                },
                git_engine::LogPageSelection {
                    positive_refs: &[second.to_string()],
                    filter: &git_engine::LogFilter::default(),
                    graph: true,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        assert_eq!(page.nodes.len(), 1);
        assert_eq!(page.nodes[0].sha, expected.to_string());
        let text = git_engine::render_graph_page(
            &fixture.path.to_string_lossy(),
            cursor.as_ref(),
            &page,
            true,
            &hidden_refs,
            &git_engine::LogFilter::default(),
            test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
        )
        .unwrap();
        assert!(text.contains(summary));
        cursor = page.next_cursor;
    }
    assert!(cursor.is_none());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn long_ref_selection_emits_a_resumable_remote_cursor() {
    let fixture = common::repository();
    let first = append_dated_commit(
        &fixture.repo,
        &fixture.path,
        "two\n",
        "first visible",
        AUTHOR,
        LANE_EPOCH,
    );
    let second = append_dated_commit(
        &fixture.repo,
        &fixture.path,
        "three\n",
        "second visible",
        AUTHOR,
        LANE_EPOCH + LANE_DAY,
    );
    let name = format!(
        "refs/heads/{}",
        std::iter::repeat_n("x".repeat(LONG_REF_SEGMENT_BYTES), LONG_REF_SEGMENTS)
            .collect::<Vec<_>>()
            .join("/")
    );
    fixture.repo.reference(&name, fixture.head, true, "hidden tip").unwrap();
    let hidden_ref = format!("^{name}");
    let hidden = std::iter::repeat_n(hidden_ref.as_str(), LONG_REF_REPETITIONS).collect::<Vec<_>>();
    assert_eq!(hidden.len(), LONG_REF_REPETITIONS);

    let (runtime, client_data, serving) =
        remote_log_server(&fixture.path, TransportLimits::default());

    let mut args = vec!["log", "--graph", "--limit", "1", "HEAD"];
    args.extend(hidden.iter().copied());
    let (exit, first_page) = json_remote_log(runtime.path(), client_data.path(), args).await;
    assert_eq!(exit, 0, "{first_page}");
    let page = &first_page["result"]["data"];
    assert_eq!(page["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(page["nodes"][0]["sha"], second.to_string());
    let cursor = next_cursor(page).unwrap();
    assert!(cursor.len() < hidden_ref.len() * hidden.len());
    let selected = log::parse_cursor(&cursor).unwrap();
    let digest = selected.position.rsplit_once(SELECTION_CURSOR_SEPARATOR).unwrap().1;
    assert_eq!(digest.len(), SELECTION_DIGEST_HEX_BYTES);
    let mut resume = vec!["log", "--graph", "--limit", "1", "--cursor", &cursor, "HEAD"];
    resume.extend(hidden.iter().copied());
    let (exit, second_page) = json_remote_log(runtime.path(), client_data.path(), resume).await;
    assert_eq!(exit, 0, "{second_page}");
    let page = &second_page["result"]["data"];
    assert_eq!(page["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(page["nodes"][0]["sha"], first.to_string());
    assert!(next_cursor(page).is_none());

    let target = Target::open(&GlobalArgs {
        remote: Some(runtime.path().to_path_buf()),
        grant: Some(REMOTE_LOG_GRANT.to_owned()),
        ..GlobalArgs::default()
    })
    .await
    .unwrap();
    let positives = vec![second.to_string(); LARGE_SELECTION_REFS];
    let hidden_refs = vec![fixture.head.to_string(); LARGE_SELECTION_REFS];
    assert_eq!(positives.len(), LARGE_SELECTION_REFS);
    assert_eq!(hidden_refs.len(), LARGE_SELECTION_REFS);
    let first_request = ReadOperation::LogPage {
        request: GraphPageRequest {
            seed_filter: Some(GraphSeedFilter { hidden_refs: hidden_refs.clone(), solo_ref: None }),
            pinned_sha: None,
            cursor: None,
            limit: 1,
        },
        positive_refs: positives.clone(),
        filter: git_engine::LogFilter::default(),
        graph: false,
        oneline: true,
        cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
    };
    let first_bytes =
        serde_json::to_vec(&RepositoryOperation::Read(first_request.clone())).unwrap().len();
    let request_bound = shared_types::remote_protocol::MAX_REQUEST_BYTES
        - shared_types::remote_protocol::MIN_FRAME_BYTES;
    assert!(first_bytes <= request_bound);
    let ReadResult::LogPage { page, .. } = target.read(first_request).await.unwrap() else {
        panic!("expected first log page")
    };
    assert_eq!(page.nodes.len(), 1);
    assert_eq!(page.nodes[0].sha, second.to_string());
    let cursor = page.next_cursor.unwrap();
    let captured =
        git_engine::capture_streamed_log_selection(fixture.path.to_str().unwrap(), &cursor)
            .unwrap();
    assert_eq!(captured.0.unwrap().hidden_refs, hidden_refs);
    assert_eq!(captured.1, positives);
    let next_request = ReadOperation::LogPage {
        request: GraphPageRequest {
            seed_filter: None,
            pinned_sha: None,
            cursor: Some(cursor),
            limit: 1,
        },
        positive_refs: Vec::new(),
        filter: git_engine::LogFilter::default(),
        graph: false,
        oneline: true,
        cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
    };
    let next_bytes =
        serde_json::to_vec(&RepositoryOperation::Read(next_request.clone())).unwrap().len();
    assert!(next_bytes <= first_bytes);
    assert!(next_bytes <= request_bound);
    let ReadResult::LogPage { page, .. } = target.read(next_request).await.unwrap() else {
        panic!("expected continuation log page")
    };
    assert_eq!(page.nodes.len(), 1);
    assert_eq!(page.nodes[0].sha, first.to_string());
    assert!(page.next_cursor.is_none());
    let bound = shared_types::remote_protocol::MAX_REQUEST_BYTES;
    let padding = bound * BASE64_INPUT_BLOCK_BYTES / BASE64_OUTPUT_BLOCK_BYTES;
    let near_path = format!(
        ".{}{}",
        "/".repeat(padding - shared_types::remote_protocol::MIN_FRAME_BYTES),
        TRACKED
    );
    let first_page = log::run(
        &target,
        log::LogRequest {
            limit: Some(1),
            cursor: None,
            graph: false,
            filter: git_engine::LogFilter::default(),
            oneline: true,
            refs: Vec::new(),
            paths: vec![near_path.clone()],
        },
    )
    .await
    .unwrap();
    let page = &first_page.result["data"];
    assert_eq!(page["commits"].as_array().unwrap().len(), 1);
    assert_eq!(page["commits"][0]["sha"], second.to_string());
    let cursor = next_cursor(page).unwrap();
    let parsed = log::parse_cursor(&cursor).unwrap();
    assert!(cursor.len() <= bound);
    assert!(parsed.position.len() >= bound - NEAR_BOUND_PATH_CURSOR_WINDOW_BYTES);
    let resumed = log::run(
        &target,
        log::LogRequest {
            limit: Some(1),
            cursor: Some(parsed),
            graph: false,
            filter: git_engine::LogFilter::default(),
            oneline: true,
            refs: Vec::new(),
            paths: vec![near_path.clone()],
        },
    )
    .await
    .unwrap();
    assert_eq!(resumed.result["data"]["commits"].as_array().unwrap().len(), 1);
    assert_eq!(resumed.result["data"]["commits"][0]["sha"], first.to_string());

    let oversized_path = format!(".{}{}", "/".repeat(padding), TRACKED);
    let selection = serde_json::json!({"refs": [], "paths": [&oversized_path]});
    let bytes = serde_json::to_vec(&selection).unwrap();
    assert!(bytes.len() <= bound);
    assert!(URL_SAFE_NO_PAD.encode(bytes).len() > bound);
    let result = log::run(
        &target,
        log::LogRequest {
            limit: Some(1),
            cursor: None,
            graph: false,
            filter: git_engine::LogFilter::default(),
            oneline: true,
            refs: Vec::new(),
            paths: vec![oversized_path],
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(Failure::Local(shared_errors::Error::Validation { reason }))
            if reason == "path history cursor exceeds the input bound"
    ));
    let oversized_cursor =
        GraphCursor { snapshot_id: PATH_LOG_CURSOR_KIND.to_owned(), position: "x".repeat(bound) };
    let result = log::run(
        &target,
        log::LogRequest {
            limit: Some(1),
            cursor: Some(oversized_cursor),
            graph: false,
            filter: git_engine::LogFilter::default(),
            oneline: true,
            refs: Vec::new(),
            paths: vec![near_path.clone()],
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(Failure::Local(shared_errors::Error::Validation { reason }))
            if reason == "path history cursor exceeds the input bound"
    ));
    let malformed_cursor =
        GraphCursor { snapshot_id: PATH_LOG_CURSOR_KIND.to_owned(), position: "1~!".to_owned() };
    let result = log::run(
        &target,
        log::LogRequest {
            limit: Some(1),
            cursor: Some(malformed_cursor),
            graph: false,
            filter: git_engine::LogFilter::default(),
            oneline: true,
            refs: Vec::new(),
            paths: vec![near_path],
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(Failure::Local(shared_errors::Error::GraphCursorRejected { detail, .. }))
            if detail == "path history cursor is malformed"
    ));
    target.close().await.unwrap();
    serving.abort();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn remote_log_pages_with_reduced_limit_and_rejects_unresumable_minimum_limit() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second visible");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third visible");
    let expected = [third.to_string(), second.to_string(), fixture.head.to_string()];

    let reduced = TransportLimits {
        request_bytes: REDUCED_REMOTE_REQUEST_BYTES,
        ..TransportLimits::default()
    };
    let (runtime, client_data, serving) = remote_log_server(&fixture.path, reduced);
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let mut args = vec!["log", "--oneline", "--limit", "1"];
        if let Some(value) = cursor.as_deref() {
            args.extend(["--cursor", value]);
        }
        let (exit, reply) = json_remote_log(runtime.path(), client_data.path(), args).await;
        assert_eq!(exit, 0, "{reply}");
        let page = &reply["result"]["data"];
        let nodes = page["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        seen.push(nodes[0]["sha"].as_str().unwrap().to_owned());
        cursor = next_cursor(page);
        if let Some(value) = cursor.as_ref() {
            assert!(value.len() < REDUCED_REMOTE_REQUEST_BYTES);
        } else {
            break;
        }
        assert!(seen.len() < expected.len());
    }
    assert_eq!(seen, expected);

    let tree = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let roots = (0..REDUCED_REMOTE_GRAPH_PARENTS)
        .map(|index| {
            fixture
                .repo
                .commit(None, &signature, &signature, &format!("root {index}"), &tree, &[])
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert!(roots.len() > 1);
    let mut parents = vec![fixture.repo.head().unwrap().peel_to_commit().unwrap()];
    parents.extend(roots.iter().map(|oid| fixture.repo.find_commit(*oid).unwrap()));
    let parent_refs = parents.iter().collect::<Vec<_>>();
    let merge = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "wide merge", &tree, &parent_refs)
        .unwrap();
    let (exit, reply) = json_remote_log(
        runtime.path(),
        client_data.path(),
        ["log", "--graph", "--oneline", "--limit", "1"].to_vec(),
    )
    .await;
    assert_eq!(exit, 0, "{reply}");
    let page = &reply["result"]["data"];
    assert_eq!(page["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(page["nodes"][0]["sha"], merge.to_string());
    let cursor = next_cursor(page).unwrap();
    assert!(cursor.len() < REDUCED_REMOTE_REQUEST_BYTES);
    let (exit, reply) = json_remote_log(
        runtime.path(),
        client_data.path(),
        ["log", "--graph", "--oneline", "--limit", "1", "--cursor", &cursor].to_vec(),
    )
    .await;
    assert_eq!(exit, 0, "{reply}");
    let resumed = &reply["result"]["data"]["nodes"];
    assert_eq!(resumed.as_array().unwrap().len(), 1);
    assert!(parents.iter().any(|commit| resumed[0]["sha"] == commit.id().to_string()));
    serving.abort();

    let minimum = TransportLimits {
        request_bytes: MINIMUM_REMOTE_REQUEST_BYTES,
        ..TransportLimits::default()
    };
    let (runtime, client_data, serving) = remote_log_server(&fixture.path, minimum);
    let mut args = vec!["log", "--oneline", "--limit", "1"];
    args.extend(std::iter::repeat_n("HEAD", MINIMUM_LIMIT_REFS));
    let operation = RepositoryOperation::Read(ReadOperation::LogPage {
        request: GraphPageRequest { seed_filter: None, pinned_sha: None, cursor: None, limit: 1 },
        positive_refs: std::iter::repeat_n(fixture.head.to_string(), MINIMUM_LIMIT_REFS).collect(),
        filter: git_engine::LogFilter::default(),
        graph: false,
        oneline: true,
        cursor_budget_bytes: git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
    });
    assert!(serde_json::to_vec(&operation).unwrap().len() > MINIMUM_REMOTE_REQUEST_BYTES);
    let (exit, reply) = json_remote_log(runtime.path(), client_data.path(), args).await;
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("input bound"));
    serving.abort();
}

#[cfg(unix)]
fn remote_log_server(
    repository: &Path,
    limits: TransportLimits,
) -> (tempfile::TempDir, tempfile::TempDir, tokio::task::JoinHandle<()>) {
    use std::os::unix::fs::PermissionsExt;

    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        runtime.path(),
        std::fs::Permissions::from_mode(REMOTE_LOG_PRIVATE_MODE),
    )
    .unwrap();
    std::fs::write(runtime.path().join("token"), REMOTE_LOG_SECRET).unwrap();
    let client_data = tempfile::tempdir().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(repository).unwrap(),
            repository,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(repository).unwrap());
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let leases =
        Arc::new(LeaseService::new(REMOTE_LOG_LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap());
    let pages = git_engine::GraphPageStore::new_portable(test_limits()).unwrap();
    let services =
        ReadServices { graph_pages: Some(Arc::new(Mutex::new(pages))), ..ReadServices::default() };
    let binding = DaemonReadBinding::with_repositories(
        scope,
        scheduler,
        services,
        leases,
        std::env::temp_dir(),
        vec![(ProtocolText::try_from(REMOTE_LOG_GRANT.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(REMOTE_LOG_SECRET),
            RemoteIncarnationId::try_from(REMOTE_LOG_INCARNATION.to_owned()).unwrap(),
            ProtocolText::try_from("fixture".to_owned()).unwrap(),
            limits,
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    (runtime, client_data, serving)
}

#[cfg(unix)]
async fn json_remote_log(
    runtime: &Path,
    client_data: &Path,
    args: Vec<&str>,
) -> (i32, serde_json::Value) {
    let mut command = vec![
        "--remote".to_owned(),
        runtime.to_string_lossy().into_owned(),
        "--grant".to_owned(),
        REMOTE_LOG_GRANT.to_owned(),
        "--json".to_owned(),
    ];
    command.extend(args.into_iter().map(str::to_owned));
    let client_data = client_data.to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(command)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, client_data)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn log_does_not_clone_the_branch_collection_for_decorations() {
    let source = include_str!("../src/commands/log.rs");
    assert!(source.contains("async fn decorations("));
    assert!(!source.contains("branches.clone()"));
}

fn append_commit(
    repo: &git2::Repository,
    directory: &Path,
    contents: &str,
    message: &str,
) -> git2::Oid {
    std::fs::write(directory.join(TRACKED), contents).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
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
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::new(author, EMAIL, &git2::Time::new(timestamp, 0)).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

fn git_log_shas(directory: &Path, flags: &[&str]) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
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
fn log_author_filter_with_no_matches_returns_an_empty_page() {
    let fixture = common::repository();
    let expected = git_log_shas(&fixture.path, &["--author=Nobody"]);
    assert!(expected.is_empty());
    let (exit, reply) = json_in(&fixture.path, ["log", "--author=Nobody"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), expected.len());
}

#[test]
fn log_graph_and_oneline_render_commit_rows() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let graph = gv_in(&fixture.path, ["log", "--graph", "--oneline"]);
    assert!(graph.status.success());
    let text = String::from_utf8(graph.stdout).unwrap();
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["log", "--graph", "--oneline", "--no-decorate"])
        .output()
        .unwrap();
    assert!(stock.status.success());
    assert_eq!(text, String::from_utf8(stock.stdout).unwrap());
    assert!(text.contains(&second.to_string()[..7]));
    let oneline = gv_in(&fixture.path, ["log", "--oneline"]);
    assert!(oneline.status.success());
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["log", "--oneline", "--no-decorate"])
        .output()
        .unwrap();
    assert!(stock.status.success());
    assert_eq!(oneline.stdout, stock.stdout);
    let (exit, reply) = json_in(&fixture.path, ["log", "--graph", "--oneline"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    assert_eq!(reply["result"]["data"]["nodes"].as_array().unwrap().len(), 2);
}

#[test]
fn graph_log_resumes_after_emitted_commit_objects_are_removed() {
    let fixture = common::repository();
    append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["log", "--graph", "--oneline", "--no-decorate"])
        .output()
        .unwrap();
    assert!(expected.status.success());
    let expected = String::from_utf8(expected.stdout).unwrap();
    let expected_rows = git_log_shas(&fixture.path, &["--topo-order"]);
    assert_eq!(expected_rows.len(), 3);
    let mut cursor = None;
    let mut text = String::new();
    for (index, sha) in expected_rows.iter().enumerate() {
        let mut args = vec!["log", "--graph", "--oneline", "--limit", "1"];
        if let Some(value) = cursor.as_deref() {
            args.extend(["--cursor", value]);
        }
        let rendered = gv_in(&fixture.path, &args);
        assert!(rendered.status.success(), "{}", String::from_utf8_lossy(&rendered.stderr));
        let rendered = String::from_utf8(rendered.stdout).unwrap();
        let page_text = rendered.split("next ").next().unwrap();
        text.push_str(page_text);
        let (exit, reply) = json_in(&fixture.path, &args);
        assert_eq!(exit, 0, "{reply}");
        let page = &reply["result"]["data"];
        assert_eq!(page["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(page["nodes"][0]["sha"].as_str(), Some(sha.as_str()));
        cursor = page["nextCursor"].as_object().map(|value| {
            format!(
                "{}:{}",
                value["snapshotId"].as_str().unwrap(),
                value["position"].as_str().unwrap()
            )
        });
        if index + 1 < expected_rows.len() {
            assert!(cursor.is_some());
        }
        let object = fixture.repo.path().join("objects").join(&sha[..2]).join(&sha[2..]);
        std::fs::remove_file(&object).unwrap();
        assert!(!object.exists());
    }
    assert!(cursor.is_none());
    assert_eq!(text, expected);
}

#[test]
fn log_graph_and_oneline_escape_commit_subject_controls() {
    let fixture = common::repository();
    append_commit(&fixture.repo, &fixture.path, "two\n", "subject \x1b[31mred\x1b[0m end");
    for flags in [vec!["--graph"], vec!["--oneline"], vec!["--graph", "--oneline"]] {
        let stock = Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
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
    fixture.repo.config().unwrap().set_str("user.name", AUTHOR).unwrap();
    fixture.repo.config().unwrap().set_str("user.email", EMAIL).unwrap();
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

#[test]
fn log_oneline_honors_configured_abbreviation_and_ambiguity() {
    let fixture = common::repository();
    let head = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    fixture.repo.config().unwrap().set_i32("core.abbrev", CONFIGURED_ABBREV).unwrap();
    assert_eq!(git_abbrev(&fixture.path).len(), CONFIGURED_ABBREV as usize);
    assert_git_log_text(&fixture.path, &["--oneline"]);
    fixture.repo.config().unwrap().set_i32("core.abbrev", AMBIGUOUS_ABBREV).unwrap();
    const MAX_BLOBS: usize = 1_000_000;
    let head_hex = head.to_string();
    let prefix = &head_hex[..AMBIGUOUS_ABBREV as usize];
    let mut collision = false;
    for number in 0..MAX_BLOBS {
        let blob =
            fixture.repo.blob(format!("abbreviation collision {number}").as_bytes()).unwrap();
        if blob.to_string().starts_with(prefix) {
            collision = true;
            break;
        }
    }
    assert!(collision, "failed to create an ambiguous four-character prefix");
    assert!(git_abbrev(&fixture.path).len() > AMBIGUOUS_ABBREV as usize);
    assert_git_log_text(&fixture.path, &["--oneline"]);
}

fn git_abbrev(directory: &Path) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["log", "-1", "--format=%h"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn git_in(directory: &Path, args: &[&str]) {
    let output = Command::new("git").arg("-C").arg(directory).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn commit_file(directory: &Path, name: &str, contents: &str, message: &str) {
    std::fs::write(directory.join(name), contents).unwrap();
    git_in(directory, &["add", name]);
    git_in(directory, &["commit", "-m", message]);
}

fn commit_file_at(directory: &Path, name: &str, contents: &str, message: &str, date: &str) {
    std::fs::write(directory.join(name), contents).unwrap();
    git_in(directory, &["add", name]);
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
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
    let expected = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["log", "--no-decorate"])
        .args(flags)
        .output()
        .unwrap();
    assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
    assert_eq!(actual.stdout, expected.stdout);
}

#[test]
fn implicit_head_log_excludes_other_branch_from_json_and_stock_text() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    git_in(&fixture.path, &["switch", "-c", "side"]);
    let side = append_commit(&fixture.repo, &fixture.path, "side\n", "side only");
    git_in(&fixture.path, &["switch", &branch]);
    let head = append_commit(&fixture.repo, &fixture.path, "head\n", "head only");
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
    fixture.repo.config().unwrap().set_str("user.name", AUTHOR).unwrap();
    fixture.repo.config().unwrap().set_str("user.email", EMAIL).unwrap();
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
fn log_lists_every_commit_with_short_sha_and_summary() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected_population = 3;
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    assert_eq!(expected_shas.len(), expected_population);

    let (exit, reply) = json_in(&fixture.path, ["log"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), expected_population);
    assert_eq!(reply["result"]["data"]["hasMore"], false);
    let actual_shas: BTreeSet<String> =
        nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()).collect();
    assert_eq!(actual_shas, expected_shas);

    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert_eq!(text.lines().count(), expected_population);
    assert!(text.contains("third"));
    assert!(text.contains("second"));
    assert!(text.contains("fixture"));
}

#[test]
fn log_decorates_the_head_commit_with_the_current_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let human = gv_in(&fixture.path, ["log"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("HEAD -> {branch}")), "{text}");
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
fn annotated_tag_log_resumes_with_the_peeled_commit_snapshot() {
    let fixture = common::repository();
    let tip = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let commit = fixture.repo.find_commit(tip).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let tag =
        fixture.repo.tag("annotated", commit.as_object(), &signature, "release", false).unwrap();
    assert_ne!(tag, tip);
    let args = ["log", "--graph", "--limit", "1", "annotated"];
    let (exit, first) = json_in(&fixture.path, args);
    assert_eq!(exit, 0, "{first}");
    let page = &first["result"]["data"];
    assert_eq!(page["nodes"][0]["sha"], tip.to_string());
    let cursor = next_cursor(page).unwrap();
    let object =
        fixture.repo.path().join("objects").join(&tip.to_string()[..2]).join(&tip.to_string()[2..]);
    std::fs::remove_file(&object).unwrap();
    assert!(!object.exists());
    let (exit, resumed) = json_in(
        &fixture.path,
        ["log", "--graph", "--limit", "1", "--cursor", &cursor, "annotated"],
    );
    assert_eq!(exit, 0, "{resumed}");
    let resumed_page = &resumed["result"]["data"];
    assert_eq!(resumed_page["nodes"][0]["sha"], fixture.head.to_string());
    assert!(next_cursor(resumed_page).is_none());
}

#[test]
fn parent_expression_log_resumes_after_its_target_commit_is_deleted() {
    let fixture = common::repository();
    let middle = append_commit(&fixture.repo, &fixture.path, "two\n", "middle");
    append_commit(&fixture.repo, &fixture.path, "three\n", "newest");
    let (exit, first) = json_in(&fixture.path, ["log", "--graph", "--limit", "1", "HEAD~1"]);
    assert_eq!(exit, 0, "{first}");
    let page = &first["result"]["data"];
    assert_eq!(page["nodes"][0]["sha"], middle.to_string());
    let cursor = next_cursor(page).unwrap();
    let object = fixture
        .repo
        .path()
        .join("objects")
        .join(&middle.to_string()[..2])
        .join(&middle.to_string()[2..]);
    std::fs::remove_file(&object).unwrap();
    assert!(!object.exists());
    let (exit, resumed) =
        json_in(&fixture.path, ["log", "--graph", "--limit", "1", "--cursor", &cursor, "HEAD~1"]);
    assert_eq!(exit, 0, "{resumed}");
    let resumed_page = &resumed["result"]["data"];
    assert_eq!(resumed_page["nodes"][0]["sha"], fixture.head.to_string());
    assert!(next_cursor(resumed_page).is_none());
}

#[test]
fn a_zero_limit_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "0"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_non_numeric_limit_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "many"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_limit_above_the_page_bound_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let bound = test_limits().max_page_nodes;
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", &(bound + 1).to_string()]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn hidden_ref_excludes_reachable_commits_with_or_without_a_positive_ref() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    fixture.repo.reference("refs/heads/old", second, true, "old tip").unwrap();
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let full = format!("refs/heads/{branch}");
    let hidden = "^refs/heads/old";
    for refs in [vec![full.as_str(), hidden], vec![full.as_str(), "refs/heads/old", hidden]] {
        let mut args = vec!["log"];
        args.extend(refs);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["sha"], third.to_string());
    }
    let (exit, reply) = json_in(&fixture.path, ["log", hidden]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    assert!(walk.count() > 0);
    assert_eq!(nodes.len(), 0);
    let (exit, reply) = json_in(&fixture.path, ["log", &full, &format!("^{full}")]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 0);
    assert_ne!(third, second);
    assert_ne!(second, fixture.head);
}

#[test]
fn hidden_ref_log_matches_stock_git_for_positive_revisions() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, &fixture.path, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let main = append_commit(&fixture.repo, &fixture.path, "three\n", "main");
    let head = fixture.repo.head().unwrap().name().unwrap().to_owned();
    for refs in [
        vec![head.as_str(), "^refs/heads/old"],
        vec![head.as_str(), "refs/heads/old", "^refs/heads/old"],
    ] {
        let stock = std::process::Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .arg("rev-list")
            .args(&refs)
            .output()
            .unwrap();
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
fn an_empty_hidden_ref_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["log", "^"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn a_solo_positive_ref_filter_limits_the_page_to_its_ancestry() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let full = format!("refs/heads/{branch}");
    let (exit, reply) = json_in(&fixture.path, ["log", &full]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["sha"], fixture.head.to_string());
}

#[test]
fn log_resolves_short_ids_and_parent_expressions() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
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
fn hidden_short_id_and_parent_expression_are_accepted() {
    let fixture = common::repository();
    append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let mut walk = fixture.repo.revwalk().unwrap();
    walk.push_head().unwrap();
    assert!(walk.count() > 0);
    let short = &fixture.head.to_string()[..8];
    for hidden in [format!("^{short}"), "^HEAD~1".to_owned()] {
        let (exit, reply) = json_in(&fixture.path, ["log", &hidden]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 0);
    }
}

#[tokio::test]
async fn cursor_pagination_produces_disjoint_pages_covering_the_full_history() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    let expected_population = expected_shas.len();
    assert_eq!(expected_population, 3);

    let global = GlobalArgs {
        repo: Some(fixture.path.clone()),
        json: false,
        remote: None,
        daemon: None,
        grant: None,
        interactive_credentials: false,
    };
    let target = Target::open(&global).await.unwrap();

    let mut seen = BTreeSet::new();
    let mut cursor = None;
    let mut pages = 0u32;
    loop {
        let request = GraphPageRequest {
            pinned_sha: None,
            seed_filter: None,
            cursor: cursor.clone(),
            limit: 1,
        };
        let result = target.read(ReadOperation::GraphPage { request }).await.unwrap();
        let ReadResult::GraphPage(page) = result else {
            unreachable!("expected a graph page result");
        };
        pages += 1;
        for node in &page.nodes {
            assert!(seen.insert(node.sha.clone()), "duplicate sha across pages: {}", node.sha);
        }
        match (page.has_more, page.next_cursor.clone()) {
            (true, Some(next)) => cursor = Some(next),
            _ => break,
        }
    }
    assert_eq!(pages as usize, expected_population, "one page per commit at limit=1");
    assert_eq!(seen, expected_shas);
    target.close().await.unwrap();
}

#[test]
fn printed_cursor_resumes_across_cli_processes() {
    let fixture = common::repository();
    let second = append_commit(&fixture.repo, &fixture.path, "two\n", "second");
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let expected_shas: BTreeSet<String> =
        [fixture.head.to_string(), second.to_string(), third.to_string()].into_iter().collect();
    assert_eq!(expected_shas.len(), 3);

    let human = gv_in(&fixture.path, ["log", "--limit", "1"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    let cursor = text.lines().find_map(|line| line.strip_prefix("next ")).unwrap();

    let mut seen = BTreeSet::new();
    let mut pages = 0;
    let mut next = Some(cursor.to_owned());
    while let Some(cursor) = next {
        let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1", "--cursor", &cursor]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let page = &reply["result"]["data"];
        let nodes = page["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(seen.insert(nodes[0]["sha"].as_str().unwrap().to_owned()));
        pages += 1;
        next = page["nextCursor"].as_object().map(|value| {
            format!(
                "{}:{}",
                value["snapshotId"].as_str().unwrap(),
                value["position"].as_str().unwrap()
            )
        });
    }
    assert_eq!(pages, 2);
    assert_eq!(seen.len(), 2);
    assert!(seen.is_subset(&expected_shas));
    let first = expected_shas.difference(&seen).collect::<Vec<_>>();
    assert_eq!(first.len(), 1);
    assert!(text.contains(&first[0][..7]));
}

#[test]
fn printed_cursor_resumes_across_cli_processes_with_exclusion() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, &fixture.path, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let fourth = append_commit(&fixture.repo, &fixture.path, "four\n", "fourth");
    let branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    assert_ne!(third, fourth);

    let first = gv_in(&fixture.path, ["log", "--limit", "1", &branch, "^refs/heads/old"]);
    assert!(first.status.success());
    let text = String::from_utf8(first.stdout).unwrap();
    assert!(text.contains(&fourth.to_string()[..7]));
    let cursor = text.lines().find_map(|line| line.strip_prefix("next ")).unwrap();
    let (exit, reply) = json_in(
        &fixture.path,
        ["log", "--limit", "1", "--cursor", cursor, &branch, "^refs/heads/old"],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "log", "graphPage");
    let page = &reply["result"]["data"];
    let nodes = page["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["sha"], third.to_string());
    assert_eq!(page["hasMore"], false);
}

#[test]
fn printed_cursor_rejects_a_different_exclusion_in_a_new_process() {
    let fixture = common::repository();
    let old = append_commit(&fixture.repo, &fixture.path, "two\n", "old");
    fixture.repo.reference("refs/heads/old", old, true, "old tip").unwrap();
    let third = append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    append_commit(&fixture.repo, &fixture.path, "four\n", "fourth");
    fixture.repo.reference("refs/heads/third", third, true, "third tip").unwrap();
    let branch = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "1", &branch, "^refs/heads/old"]);
    assert_eq!(exit, 0, "{reply}");
    let value = &reply["result"]["data"]["nextCursor"];
    assert!(value.is_object());
    let cursor = format!(
        "{}:{}",
        value["snapshotId"].as_str().unwrap(),
        value["position"].as_str().unwrap()
    );
    let (exit, reply) = json_in(
        &fixture.path,
        ["log", "--limit", "1", "--cursor", &cursor, &branch, "^refs/heads/third"],
    );
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");
}

#[test]
fn portable_cursor_rejects_tampering_and_resumes_captured_history() {
    let fixture = common::repository();
    append_commit(&fixture.repo, &fixture.path, "two\n", "second");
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
    append_commit(&other.repo, &other.path, "two\n", "second");
    let (exit, reply) = json_in(&other.path, ["log", "--cursor", &cursor]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "graph_cursor_rejected", "invalid_input");

    append_commit(&fixture.repo, &fixture.path, "three\n", "third");
    let (exit, reply) = json_in(&fixture.path, ["log", "--cursor", &cursor]);
    assert_eq!(exit, 0);
    assert_success(&reply, "log", "graphPage");
    assert_eq!(reply["result"]["data"]["nodes"][0]["summary"], "fixture");
}

#[test]
fn plain_log_reports_response_budget_truncation() {
    let fixture = common::repository();
    const LARGE_SUMMARY_BYTES: usize = 600;
    const COMMIT_COUNT: usize = 2_000;
    for index in 0..COMMIT_COUNT {
        let summary = format!("{index} {}", "x".repeat(LARGE_SUMMARY_BYTES));
        append_commit(&fixture.repo, &fixture.path, &summary, &summary);
    }
    let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "5000"]);
    assert_eq!(exit, 0, "{reply}");
    let page = &reply["result"]["data"];
    assert_eq!(page["truncation"], "responseSizeBudgetExhausted");
    let nodes = page["nodes"].as_array().unwrap();
    assert!(!nodes.is_empty());
    assert!(nodes.len() < COMMIT_COUNT);
    let mut total = nodes.len();
    let mut previous = nodes.last().unwrap()["sha"].clone();
    let mut cursor = next_cursor(page);
    while let Some(value) = cursor {
        let (exit, reply) = json_in(&fixture.path, ["log", "--limit", "5000", "--cursor", &value]);
        assert_eq!(exit, 0, "{reply}");
        let page = &reply["result"]["data"];
        let next_nodes = page["nodes"].as_array().unwrap();
        assert!(!next_nodes.is_empty());
        assert_ne!(previous, next_nodes[0]["sha"]);
        previous = next_nodes.last().unwrap()["sha"].clone();
        total += next_nodes.len();
        assert!(total <= COMMIT_COUNT + 1);
        cursor = next_cursor(page);
    }
    assert_eq!(total, COMMIT_COUNT + 1);
    let plain = gv_in(&fixture.path, ["log", "--limit", "5000"]);
    assert!(plain.status.success());
    assert!(
        String::from_utf8(plain.stdout)
            .unwrap()
            .contains("truncated: response size budget exhausted\n")
    );
}

#[test]
fn emitted_log_cursor_pages_large_history_to_the_unpaged_log() {
    const NEXT_LINE_PREFIX: &str = "next ";
    const TRUNCATED_LINE: &str = "truncated: response size budget exhausted\n";
    let fixture = common::repository();
    for index in 0..LARGE_PAGE_HISTORY_COMMITS {
        let summary = format!("{index} {}", "x".repeat(LARGE_PAGE_SUMMARY_BYTES));
        append_commit(&fixture.repo, &fixture.path, &summary, &summary);
    }
    let unpaged = gv_in(&fixture.path, ["log", "--oneline"]);
    assert!(unpaged.status.success(), "{}", String::from_utf8_lossy(&unpaged.stderr));
    let population = unpaged.stdout.iter().filter(|byte| **byte == b'\n').count();
    assert!(population >= LARGE_PAGE_POPULATION_FLOOR);
    assert_eq!(population, LARGE_PAGE_HISTORY_COMMITS + 1);

    let mut combined = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    let mut truncated_pages = 0;
    loop {
        let mut args = vec!["log", "--oneline", "--limit", LARGE_PAGE_LIMIT];
        if let Some(value) = cursor.as_deref() {
            args.extend(["--cursor", value]);
        }
        let output = gv_in(&fixture.path, args);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let rendered = String::from_utf8(output.stdout).unwrap();
        let diagnostics = String::from_utf8(output.stderr).unwrap();
        cursor = None;
        for line in rendered.split_inclusive('\n') {
            assert!(!line.starts_with(NEXT_LINE_PREFIX));
            if line == TRUNCATED_LINE {
                truncated_pages += 1;
            } else {
                combined.extend_from_slice(line.as_bytes());
            }
        }
        for line in diagnostics.split_inclusive('\n') {
            if let Some(value) = line.strip_prefix(NEXT_LINE_PREFIX) {
                let value = value.trim_end();
                let (_, position) = value.split_once(':').unwrap();
                let (position, _) = position.split_once('~').unwrap();
                assert!(position.len() <= git_engine::MAX_STREAMED_LOG_CURSOR_BYTES);
                cursor = Some(value.to_owned());
            }
        }
        pages += 1;
        assert!(pages <= population);
        if cursor.is_none() {
            break;
        }
    }
    assert!(pages > 1);
    assert!(truncated_pages > 0);
    assert_eq!(combined, unpaged.stdout);
}

#[cfg(unix)]
#[test]
fn first_log_page_requests_only_its_rows_from_git() {
    let fixture = common::repository();
    const HISTORY_LENGTH: usize = 60;
    const PAGE_LENGTH: usize = 5;
    for index in 0..HISTORY_LENGTH {
        append_commit(&fixture.repo, &fixture.path, &index.to_string(), &index.to_string());
    }
    let expected = git_log_shas(&fixture.path, &["--max-count=5"]);
    assert_eq!(expected.len(), PAGE_LENGTH);
    let wrapper_dir = tempfile::tempdir().unwrap();
    let git_path = String::from_utf8(Command::new("which").arg("git").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned();
    let wrapper = wrapper_dir.path().join("git");
    std::fs::write(
        &wrapper,
        "#!/bin/sh\nfor arg in \"$@\"; do case \"$arg\" in --max-count=*) count=${arg#--max-count=}; test \"$count\" -le 6 || exit 86;; esac; done\nexec \"$REAL_GIT\" \"$@\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", wrapper_dir.path().display(), std::env::var("PATH").unwrap());
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["log", "--limit", "5"])
        .env("PATH", path)
        .env("REAL_GIT", git_path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let actual: Vec<_> = reply["result"]["data"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["sha"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(actual, expected);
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
            let expected = Command::new("git")
                .arg("-C")
                .arg(&fixture.path)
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
                cursor = None;
                let oneline = selection.contains(&"--oneline");
                let cursor_stream = if oneline { &diagnostics } else { &rendered };
                for line in rendered.split_inclusive('\n') {
                    match line.strip_prefix(NEXT_LINE_PREFIX) {
                        Some(_) if !oneline => {}
                        Some(_) => panic!("oneline stdout carries the cursor"),
                        None => text.push_str(line),
                    }
                }
                for line in cursor_stream.split_inclusive('\n') {
                    if let Some(value) = line.strip_prefix(NEXT_LINE_PREFIX) {
                        cursor = Some(value.trim_end().to_owned());
                    }
                }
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
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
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

struct Lanes {
    branch: String,
    tips: Vec<String>,
}

fn lane_date(offset: i64) -> String {
    format!("{} +0000", LANE_EPOCH + offset)
}

fn git_stdout(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(directory).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn lanes(fixture: &common::Fixture) -> Lanes {
    fixture.repo.config().unwrap().set_str("user.name", AUTHOR).unwrap();
    fixture.repo.config().unwrap().set_str("user.email", EMAIL).unwrap();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let path = &fixture.path;
    commit_file_at(path, "m1.txt", "m1\n", "m1", &lane_date(LANE_DAY));
    git_in(path, &["branch", "old"]);
    git_in(path, &["switch", "-c", "side"]);
    commit_file_at(path, "s1.txt", "s1\n", "s1", &lane_date(3 * LANE_DAY));
    commit_file_at(path, "s2.txt", "s2\n", "s2", &lane_date(4 * LANE_DAY));
    git_in(path, &["switch", &branch]);
    commit_file_at(path, "m2.txt", "m2\n", "m2", &lane_date(2 * LANE_DAY));
    git_in(path, &["switch", "-c", LANE_FEATURE]);
    commit_file_at(path, "f1.txt", "f1\n", "f1", &lane_date(4 * LANE_DAY));
    commit_file_at(path, "f2.txt", "f2\n", "f2", &lane_date(6 * LANE_DAY - LANE_HOUR));
    git_in(path, &["switch", &branch]);
    commit_file_at(path, "m3.txt", "m3\n", "m3", &lane_date(4 * LANE_DAY));
    commit_file_at(path, "m4.txt", "m4\n", "m4", &lane_date(6 * LANE_DAY));
    let date = lane_date(7 * LANE_DAY);
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["merge", "--no-ff", "side", "-m", "merge"])
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let tips = [branch.as_str(), LANE_FEATURE, "old"]
        .iter()
        .map(|name| git_stdout(path, &["rev-parse", name]))
        .collect();
    Lanes { branch, tips }
}

fn topo_selection<'a>(selection: &[&'a str]) -> Vec<&'a str> {
    selection.iter().copied().chain(["--topo-order"]).collect()
}

fn next_cursor(page: &serde_json::Value) -> Option<String> {
    page["nextCursor"].as_object().map(|value| {
        format!("{}:{}", value["snapshotId"].as_str().unwrap(), value["position"].as_str().unwrap())
    })
}

fn matches_stock_page_bytes(actual: &[u8], stock: &[u8], cursor: Option<&str>) -> bool {
    let mut expected = stock.to_vec();
    if let Some(cursor) = cursor {
        expected.extend_from_slice(format!("next {cursor}\n").as_bytes());
    }
    actual == expected
}

#[test]
fn stock_page_comparison_rejects_extra_rendered_bytes() {
    assert!(!matches_stock_page_bytes(b"* row\nextra\n", b"* row\n", None));
    assert!(!matches_stock_page_bytes(
        b"* row\nextra\nnext snapshot:position\n",
        b"* row\n",
        Some("snapshot:position"),
    ));
}

fn remove_loose_commit(directory: &Path, sha: &str) {
    let path = directory.join(".git").join("objects").join(&sha[..2]).join(&sha[2..]);
    std::fs::remove_file(&path).unwrap();
    assert!(!path.exists());
}

#[test]
fn multi_tip_hidden_log_pages_match_git_without_reading_emitted_commits() {
    let fixture = common::repository();
    let lanes = lanes(&fixture);
    let selection = [lanes.branch.as_str(), LANE_FEATURE, LANE_HIDDEN];
    let expected = git_log_shas(&fixture.path, &selection);
    assert_eq!(expected.len(), LANE_COMMITS);
    assert_ne!(expected, git_log_shas(&fixture.path, &topo_selection(&selection)));
    let kept = lanes.tips.iter().cloned().collect::<HashSet<_>>();
    let mut actual = Vec::new();
    let mut deleted = HashSet::new();
    let mut pages = 0;
    let mut cursor: Option<String> = None;
    loop {
        let mut args = vec!["log", "--limit", LANE_PAGE_LIMIT];
        args.extend(selection);
        if let Some(value) = cursor.as_deref() {
            args.extend(["--cursor", value]);
        }
        let (exit, reply) = json_in(&fixture.path, &args);
        assert_eq!(exit, 0, "{reply}");
        let page = &reply["result"]["data"];
        let nodes = page["nodes"].as_array().unwrap();
        assert!(!nodes.is_empty());
        actual.extend(nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()));
        pages += 1;
        assert!(pages <= LANE_COMMITS);
        assert_eq!(actual, expected[..actual.len()], "page {pages}");
        cursor = next_cursor(page);
        if cursor.is_none() {
            break;
        }
        let mut remaining = vec!["rev-list"];
        remaining.extend(expected[actual.len()..].iter().map(String::as_str));
        let needed = git_stdout(&fixture.path, &remaining)
            .lines()
            .map(str::to_owned)
            .collect::<HashSet<_>>();
        for sha in &actual {
            if !kept.contains(sha) && !needed.contains(sha) && deleted.insert(sha.clone()) {
                remove_loose_commit(&fixture.path, sha);
            }
        }
    }
    assert_eq!(actual, expected);
    assert!(pages >= MIN_LANE_PAGES);
    assert!(!deleted.is_empty());
}

#[test]
fn multi_tip_hidden_graph_pages_match_git_order_and_text() {
    let fixture = common::repository();
    let lanes = lanes(&fixture);
    let selection = [lanes.branch.as_str(), LANE_FEATURE, LANE_HIDDEN];
    let flags = ["--graph", "--oneline"];
    let expected = git_log_shas(&fixture.path, &topo_selection(&selection));
    assert_eq!(expected.len(), LANE_COMMITS);
    let mut actual = Vec::new();
    let mut text = String::new();
    let mut pages = 0;
    let mut cursor: Option<String> = None;
    loop {
        let mut args = vec!["log", "--limit", LANE_PAGE_LIMIT];
        args.extend(flags);
        args.extend(selection);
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
        assert!(!nodes.is_empty());
        actual.extend(nodes.iter().map(|node| node["sha"].as_str().unwrap().to_owned()));
        pages += 1;
        assert!(pages <= LANE_COMMITS);
        assert_eq!(actual, expected[..actual.len()], "page {pages}");
        cursor = next_cursor(page);
        text.push_str(&oneline_page_text(&rendered, &diagnostics, cursor.as_deref()));
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(actual, expected);
    assert!(pages >= MIN_LANE_PAGES);
    assert!(!text.is_empty());
    let mut stock_args = flags.to_vec();
    stock_args.extend(selection);
    assert_eq!(text, stock_log_text(&fixture.path, &stock_args));
}

#[test]
fn graph_log_with_until_resumes_and_matches_git() {
    let fixture = common::repository();
    let lanes = lanes(&fixture);
    let args = ["log", "--graph", LANE_UNTIL, "--limit", "1", lanes.branch.as_str()];
    let expected =
        git_log_shas(&fixture.path, &["--topo-order", LANE_UNTIL, lanes.branch.as_str()]);
    assert!(expected.len() > 1);
    let mut actual = Vec::new();
    let mut text = String::new();
    let mut cursor = None;
    loop {
        let mut page_args = args.to_vec();
        if let Some(value) = cursor.as_deref() {
            page_args.extend(["--cursor", value]);
        }
        let (exit, reply) = json_in(&fixture.path, &page_args);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "log", "graphPage");
        let page = &reply["result"]["data"];
        let nodes = page["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        let rendered = gv_in(&fixture.path, &page_args);
        assert!(rendered.status.success(), "{}", String::from_utf8_lossy(&rendered.stderr));
        actual.push(nodes[0]["sha"].as_str().unwrap().to_owned());
        assert_eq!(actual, expected[..actual.len()]);
        cursor = next_cursor(page);
        text.push_str(&page_text(&String::from_utf8(rendered.stdout).unwrap(), cursor.as_deref()));
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(actual, expected);
    assert_eq!(
        text,
        stock_log_text(&fixture.path, &["--graph", LANE_UNTIL, lanes.branch.as_str()])
    );
}

fn oneline_page_text(rendered: &str, diagnostics: &str, cursor: Option<&str>) -> String {
    let expected = cursor.map(|cursor| format!("next {cursor}\n")).unwrap_or_default();
    assert_eq!(diagnostics, expected);
    assert!(!rendered.lines().any(|line| line.starts_with("next ")));
    rendered.to_owned()
}

fn page_text(rendered: &str, cursor: Option<&str>) -> String {
    let trailer = cursor.map(|cursor| format!("next {cursor}\n")).unwrap_or_default();
    let text = rendered.strip_suffix(trailer.as_str()).unwrap();
    assert!(matches_stock_page_bytes(rendered.as_bytes(), text.as_bytes(), cursor));
    text.to_owned()
}

fn stock_log_text(directory: &Path, args: &[&str]) -> String {
    let stock = Command::new("git")
        .arg("-C")
        .arg(directory)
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
    assert!(!actual.contains(&fixture.head.to_string()));
}
