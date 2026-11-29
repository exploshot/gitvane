use crate::common::{self, gv_in, json_in};
use clap::Parser;
use gitvane_cli::{Cli, Command};
use serde_json::{Value, json};
use shared_types::{RebaseAction, RebasePlan};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command as ProcessCommand, Stdio};

const TRACKED: &str = common::TRACKED;
const CHANGED: &str = "two\n";
const RESOLVED: &str = "resolved\n";
const EXPECTED_IPC_COMMANDS: usize = 20;
const LARGE_INPUT_BYTES: usize = 300 * 1024;
const LARGE_REBASE_PLAN_BYTES: usize = 512 * 1024;
const OVERSIZED_REBASE_PLAN_BYTES: u64 = (6 * git_engine::MAX_EDIT_BYTES + 1024 * 1024 + 1) as u64;

fn json_from_directory(directory: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(directory)
        .arg("--json")
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn commit(fixture: &common::Fixture, content: &str, message: &str) -> git2::Oid {
    fs::write(fixture.path.join(TRACKED), content).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap()
}

fn configure_committer(fixture: &common::Fixture) {
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
}

fn checkout(fixture: &common::Fixture, branch: &str) {
    fixture.repo.set_head(&format!("refs/heads/{branch}")).unwrap();
    let mut options = git2::build::CheckoutBuilder::new();
    options.force();
    fixture.repo.checkout_head(Some(&mut options)).unwrap();
}

#[test]
fn editing_tree_exposes_every_requested_ipc_command() {
    let cases: [&[&str]; EXPECTED_IPC_COMMANDS] = [
        &["git", "file", "read", TRACKED],
        &["git", "file", "save", "{}"],
        &["git", "file", "ignore", TRACKED],
        &["git", "file", "open", TRACKED],
        &["git", "file", "reveal", TRACKED],
        &["git", "patch", "apply", "patch", "--yes"],
        &["git", "patch", "from-commit", "HEAD"],
        &["git", "diff", "context", "{}"],
        &["git", "diff", "file", TRACKED],
        &["git", "diff", "wip", "HEAD"],
        &["git", "diff", "merge-base", "HEAD", "HEAD"],
        &["git", "hunk", "discard", "id", "--yes"],
        &["git", "history-edit", "apply", "{}", "--yes"],
        &["git", "history-edit", "preview", "{}"],
        &["git", "rebase", "parse", "{}"],
        &["git", "rebase", "execute", "{}", "--yes"],
        &["git", "rebase", "continue-plan", "{}", "--yes"],
        &["git", "conflicts", "resolve-plan", "[]", "--yes"],
        &["branch", "hygiene", "remove", "HEAD", "{}", "--yes"],
        &["branch", "hygiene", "undo", "topic", "--yes"],
    ];
    let mut parsed = 0;
    for case in cases {
        let args = std::iter::once("gv").chain(case.iter().copied());
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(matches!(cli.command, Command::Git { .. } | Command::Branch { .. }));
        parsed += 1;
    }
    assert_eq!(parsed, EXPECTED_IPC_COMMANDS);
}

#[test]
fn file_read_save_ignore_and_path_traversal_have_typed_results() {
    let fixture = common::repository();
    let (read_exit, read) = json_in(&fixture.path, ["git", "file", "read", TRACKED]);
    assert_eq!(read_exit, 0, "{read}");
    assert_eq!(read["result"]["kind"], "editable");
    assert_eq!(read["result"]["content"], "one\n");
    let request = json!({
        "path": TRACKED,
        "content": CHANGED,
        "version": read["result"]["version"]
    })
    .to_string();
    let (save_exit, saved) = json_in(&fixture.path, ["git", "file", "save", &request]);
    assert_eq!(save_exit, 0, "{saved}");
    assert_eq!(saved["result"]["path"], TRACKED);
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), CHANGED);
    let human = gv_in(&fixture.path, ["git", "file", "read", TRACKED]);
    assert_eq!(human.status.code(), Some(0));
    assert!(String::from_utf8(human.stdout).unwrap().contains(CHANGED));
    let (missing_exit, missing) = json_in(&fixture.path, ["git", "file", "read", "missing.txt"]);
    assert_eq!(missing_exit, 0, "{missing}");
    assert_eq!(missing["result"]["kind"], "unavailable");
    let (ignore_exit, ignored) = json_in(&fixture.path, ["git", "file", "ignore", "local.tmp"]);
    assert_eq!(ignore_exit, 0, "{ignored}");
    assert_eq!(ignored["result"], Value::Null);
    assert!(fs::read_to_string(fixture.path.join(".gitignore")).unwrap().contains("local.tmp"));
    for command in ["read", "ignore"] {
        let (exit, reply) = json_in(&fixture.path, ["git", "file", command, "../escape"]);
        assert_eq!(exit, 2, "{reply}");
        common::assert_failure(&reply, "validation", "invalid_input");
    }
}

#[test]
fn file_save_uses_repository_relative_path_from_subdirectory_read() {
    let fixture = common::repository();
    let subdirectory = fixture.path.join("nested");
    fs::create_dir(&subdirectory).unwrap();
    let (read_exit, read) =
        json_from_directory(&subdirectory, &["git", "file", "read", "../tracked.txt"]);
    assert_eq!(read_exit, 0, "{read}");
    assert_eq!(read["result"]["path"], TRACKED);
    let request = json!({
        "path": read["result"]["path"],
        "content": CHANGED,
        "version": read["result"]["version"]
    })
    .to_string();
    let (save_exit, saved) = json_from_directory(&subdirectory, &["git", "file", "save", &request]);
    assert_eq!(save_exit, 0, "{saved}");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), CHANGED);
    assert!(!subdirectory.join(TRACKED).exists());
}

#[test]
fn file_save_reads_large_request_from_file_and_stdin() {
    let fixture = common::repository();
    let (read_exit, read) = json_in(&fixture.path, ["git", "file", "read", TRACKED]);
    assert_eq!(read_exit, 0, "{read}");
    let content = "x".repeat(LARGE_INPUT_BYTES);
    let request =
        json!({"path": TRACKED, "content": content, "version": read["result"]["version"]})
            .to_string();
    assert!(request.len() > LARGE_INPUT_BYTES);
    let input = fixture.temp.path().join("save.json");
    fs::write(&input, &request).unwrap();
    let (save_exit, saved) =
        json_in(&fixture.path, ["git", "file", "save", "--input-file", input.to_str().unwrap()]);
    assert_eq!(save_exit, 0, "{saved}");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), content);
    let (read_exit, read) = json_in(&fixture.path, ["git", "file", "read", TRACKED]);
    assert_eq!(read_exit, 0, "{read}");
    let next = json!({"path": TRACKED, "content": CHANGED, "version": read["result"]["version"]})
        .to_string();
    let mut child = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["git", "file", "save", "--input-file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(next.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), CHANGED);
}

#[test]
fn patch_round_trip_and_confirmation_show_paths_and_exact_json() {
    let fixture = common::repository();
    let changed = commit(&fixture, CHANGED, "change");
    let oid = changed.to_string();
    let (from_exit, from) = json_in(&fixture.path, ["git", "patch", "from-commit", &oid]);
    assert_eq!(from_exit, 0, "{from}");
    let patch = from["result"].as_str().unwrap();
    assert!(patch.contains(TRACKED));
    let diff_start = patch.find("diff --git").unwrap();
    let diff = &patch[diff_start..];
    let plain = gv_in(&fixture.path, ["git", "patch", "from-commit", &oid]);
    assert_eq!(plain.status.code(), Some(0));
    assert_eq!(String::from_utf8(plain.stdout).unwrap(), gitvane_cli::output::terminal_safe(patch));
    let initial = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.reset(&initial, git2::ResetType::Hard, None).unwrap();
    let traversal =
        diff.replace("a/tracked.txt", "a/../escape").replace("b/tracked.txt", "b/../escape");
    let (traversal_exit, traversal_reply) =
        json_in(&fixture.path, ["git", "patch", "apply", &traversal, "--yes"]);
    assert_ne!(traversal_exit, 0, "{traversal_reply}");
    assert!(!fixture.temp.path().join("escape").exists());
    let (refused_exit, refused) = json_in(&fixture.path, ["git", "patch", "apply", diff]);
    assert_eq!(refused_exit, 2, "{refused}");
    let (apply_exit, applied) = json_in(&fixture.path, ["git", "patch", "apply", diff, "--yes"]);
    assert_eq!(apply_exit, 0, "{applied}");
    assert_eq!(applied["result"]["appliedPaths"], json!([TRACKED]));
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), CHANGED);
}

#[test]
fn patch_apply_reads_large_bounded_patch_from_file() {
    let fixture = common::repository();
    let changed = format!("one\n{}\n", "x".repeat(LARGE_INPUT_BYTES));
    let oid = commit(&fixture, &changed, "large patch");
    let (patch_exit, patch_reply) =
        json_in(&fixture.path, ["git", "patch", "from-commit", &oid.to_string()]);
    assert_eq!(patch_exit, 0, "{patch_reply}");
    let patch = patch_reply["result"].as_str().unwrap();
    let diff = &patch[patch.find("diff --git").unwrap()..];
    assert!(diff.len() > LARGE_INPUT_BYTES);
    let input = fixture.temp.path().join("large.patch");
    fs::write(&input, diff).unwrap();
    let initial = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.reset(&initial, git2::ResetType::Hard, None).unwrap();
    let (apply_exit, applied) = json_in(
        &fixture.path,
        ["git", "patch", "apply", "--input-file", input.to_str().unwrap(), "--yes"],
    );
    assert_eq!(apply_exit, 0, "{applied}");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), changed);
    fs::write(&input, vec![b'x'; git_engine::MAX_PATCH_BYTES + 1]).unwrap();
    let (oversized_exit, oversized) = json_in(
        &fixture.path,
        ["git", "patch", "apply", "--input-file", input.to_str().unwrap(), "--yes"],
    );
    assert_eq!(oversized_exit, 2, "{oversized}");
    common::assert_failure(&oversized, "validation", "invalid_input");
}

#[test]
fn hunk_discard_uses_digest_and_refuses_stale_selection() {
    let (fixture, changed_count) = common::two_hunk_repository();
    let (exit, listing) = json_in(&fixture.path, ["diff", "--hunks"]);
    assert_eq!(exit, 0, "{listing}");
    let hunks = listing["result"]["data"].as_array().unwrap();
    assert_eq!(hunks.len(), changed_count);
    let id = hunks[0]["id"].as_str().unwrap();
    let (refused_exit, _) = json_in(&fixture.path, ["git", "hunk", "discard", id]);
    assert_eq!(refused_exit, 2);
    let (discard_exit, discarded) = json_in(&fixture.path, ["git", "hunk", "discard", id, "--yes"]);
    assert_eq!(discard_exit, 0, "{discarded}");
    assert_eq!(discarded["result"], Value::Null);
    let (stale_exit, stale) = json_in(&fixture.path, ["git", "hunk", "discard", id, "--yes"]);
    assert_ne!(stale_exit, 0, "{stale}");
    let (remaining_exit, remaining) = json_in(&fixture.path, ["diff", "--hunks"]);
    assert_eq!(remaining_exit, 0, "{remaining}");
    assert_eq!(remaining["result"]["data"].as_array().unwrap().len(), changed_count - 1);
}

#[test]
fn diff_history_preview_and_merge_base_return_ipc_shapes() {
    let fixture = common::repository();
    let second = commit(&fixture, CHANGED, "change");
    let first = fixture.head.to_string();
    let second = second.to_string();
    let (base_exit, base) = json_in(&fixture.path, ["git", "diff", "merge-base", &first, &second]);
    assert_eq!(base_exit, 0, "{base}");
    assert_eq!(base["result"], first);
    let (wip_exit, wip) = json_in(&fixture.path, ["git", "diff", "wip", &first]);
    assert_eq!(wip_exit, 0, "{wip}");
    assert!(wip["result"].as_array().is_some());
    let operation = json!({"kind": "dropCommit", "commitOid": second}).to_string();
    let (preview_exit, preview) =
        json_in(&fixture.path, ["git", "history-edit", "preview", &operation]);
    assert_eq!(preview_exit, 0, "{preview}");
    assert_eq!(preview["result"]["operation"]["kind"], "dropCommit");
    let (context_exit, context) = json_in(&fixture.path, ["git", "diff", "context", "{}"]);
    assert_eq!(context_exit, 2, "{context}");
}

#[test]
fn diff_file_returns_exact_untracked_and_binary_file_results() {
    const UNTRACKED: &str = "new.txt";
    const BINARY: &str = "binary.dat";

    let fixture = common::repository();
    fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();
    fs::write(fixture.path.join(BINARY), b"\0binary").unwrap();

    let (text_exit, text) = json_in(&fixture.path, ["git", "diff", "file", UNTRACKED]);
    assert_eq!(text_exit, 0, "{text}");
    assert_eq!(text["status"], "success");
    assert_eq!(text["command"], "git.diff.file");
    assert_eq!(text["result"]["newPath"], UNTRACKED);
    assert_eq!(text["result"]["status"], "added");
    assert_eq!(text["result"]["binary"], false);
    assert_eq!(text["result"]["hunks"].as_array().unwrap().len(), 1);

    let (binary_exit, binary) = json_in(&fixture.path, ["git", "diff", "file", BINARY]);
    assert_eq!(binary_exit, 0, "{binary}");
    assert_eq!(binary["status"], "success");
    assert_eq!(binary["command"], "git.diff.file");
    assert_eq!(binary["result"]["newPath"], BINARY);
    assert_eq!(binary["result"]["binary"], true);
    assert!(binary["result"]["hunks"].as_array().unwrap().is_empty());

    let human = gv_in(&fixture.path, ["git", "diff", "file", BINARY]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains("Binary files differ"));
}

#[test]
fn diff_file_accepts_listed_non_utf8_identity_from_nested_directory() {
    const RAW_FILE: &[u8] = b"nested/non-utf8-\xff.txt";

    let fixture = common::repository();
    let nested = fixture.path.join("nested");
    fs::create_dir(&nested).unwrap();
    let relative = Path::new(OsStr::from_bytes(RAW_FILE));
    fs::write(fixture.path.join(relative), "before\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(relative).unwrap();
    index.write().unwrap();
    fs::write(fixture.path.join(relative), "after\n").unwrap();

    let (list_exit, listing) = json_from_directory(&nested, &["diff", "--name-only"]);
    assert_eq!(list_exit, 0, "{listing}");
    common::assert_success(&listing, "diff", "diffFiles");
    let files = listing["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let identity = files[0]["newPath"].as_str().unwrap();
    assert!(identity.starts_with("git-raw-path:"));

    let (exit, reply) = json_from_directory(&nested, &["git", "diff", "file", identity]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "git.diff.file");
    assert_eq!(reply["result"]["newPath"], identity);
    assert_eq!(reply["result"]["hunks"].as_array().unwrap().len(), 1);
}

#[test]
fn diff_file_refuses_invalid_raw_path_identities() {
    let fixture = common::repository();
    let nested = fixture.path.join("nested");
    fs::create_dir(&nested).unwrap();
    for identity in ["git-raw-path:xyz", "git-raw-path:2e2e2f657363617065"] {
        let (exit, reply) = json_from_directory(&nested, &["git", "diff", "file", identity]);
        assert_eq!(exit, 2, "{identity}: {reply}");
        common::assert_failure(&reply, "validation", "invalid_input");
    }
}

#[test]
fn diff_file_preserves_rename_from_either_exact_path() {
    const RENAMED: &str = "renamed.txt";

    let fixture = common::repository();
    fs::rename(fixture.path.join(TRACKED), fixture.path.join(RENAMED)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(TRACKED)).unwrap();
    index.add_path(Path::new(RENAMED)).unwrap();
    index.write().unwrap();
    for path in [TRACKED, RENAMED] {
        let (exit, reply) = json_in(&fixture.path, ["git", "diff", "file", path, "--staged"]);
        assert_eq!(exit, 0, "{path}: {reply}");
        assert_eq!(reply["status"], "success");
        assert_eq!(reply["command"], "git.diff.file");
        assert_eq!(reply["result"]["oldPath"], TRACKED);
        assert_eq!(reply["result"]["newPath"], RENAMED);
        assert_eq!(reply["result"]["status"], "renamed");
    }
}

#[test]
fn diff_file_refuses_outside_path_and_reports_unavailable_change() {
    let fixture = common::repository();
    let (outside_exit, outside) = json_in(&fixture.path, ["git", "diff", "file", "../escape"]);
    assert_eq!(outside_exit, 2, "{outside}");
    common::assert_failure(&outside, "validation", "invalid_input");

    let (missing_exit, missing) = json_in(&fixture.path, ["git", "diff", "file", TRACKED]);
    assert_eq!(missing_exit, common::INTERNAL_EXIT, "{missing}");
    common::assert_failure(&missing, "diff", "internal");
    assert!(missing["message"].as_str().unwrap().contains("no longer available"));
}

#[test]
fn diff_context_returns_the_same_structured_lines_as_the_gui_operation() {
    let fixture = common::repository();
    commit(&fixture, "first\nsecond\nthird\n", "baseline");
    fs::write(fixture.path.join(TRACKED), "first\nchanged\nthird\n").unwrap();
    let (diff_exit, diff) = json_in(&fixture.path, ["diff", TRACKED]);
    assert_eq!(diff_exit, 0, "{diff}");
    let context = &diff["result"]["data"]["context"];
    assert!(context.is_object(), "{diff}");
    let request = json!({"context": context, "oldStart": 1, "newStart": 1, "count": 1}).to_string();
    let (exit, reply) = json_in(&fixture.path, ["git", "diff", "context", &request]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"][0]["content"], "first\n");
    let plain = gv_in(&fixture.path, ["git", "diff", "context", &request]);
    assert_eq!(plain.status.code(), Some(0));
    assert!(String::from_utf8(plain.stdout).unwrap().contains("first"));
}

#[test]
fn history_edit_apply_requires_confirmation_and_returns_rebase_execution() {
    let fixture = common::repository();
    configure_committer(&fixture);
    let commit_oid = commit(&fixture, CHANGED, "old message");
    let edit = json!({
        "kind": "reword",
        "commitOid": commit_oid.to_string(),
        "message": "new message"
    })
    .to_string();
    let (refused_exit, refused) = json_in(&fixture.path, ["git", "history-edit", "apply", &edit]);
    assert_eq!(refused_exit, 2, "{refused}");
    let (exit, reply) = json_in(&fixture.path, ["git", "history-edit", "apply", &edit, "--yes"]);
    assert_eq!(exit, 0, "{reply}");
    assert!(reply["result"]["sequencerHeadOid"].as_str().is_some());
    let new_head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(new_head.message().unwrap(), "new message");
}

#[test]
fn stale_rebase_plan_is_refused_without_changing_head() {
    let fixture = common::repository();
    configure_committer(&fixture);
    let second = commit(&fixture, CHANGED, "second");
    let plan = git_engine::build_rebase_plan(
        fixture.path.to_str().unwrap(),
        &fixture.head.to_string(),
        &second.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    let plan_json = serde_json::to_string(&plan).unwrap();
    let (parse_exit, parsed) = json_in(&fixture.path, ["git", "rebase", "parse", &plan_json]);
    assert_eq!(parse_exit, 0, "{parsed}");
    assert_eq!(parsed["result"]["headOid"], second.to_string());
    let moved = commit(&fixture, "three\n", "third");
    let (execute_exit, refused) =
        json_in(&fixture.path, ["git", "rebase", "execute", &plan_json, "--yes"]);
    assert_ne!(execute_exit, 0, "{refused}");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(moved));
}

#[test]
fn rebase_parse_reads_large_plan_from_file_and_execute_reads_it_from_stdin() {
    let fixture = common::repository();
    configure_committer(&fixture);
    let head = commit(&fixture, CHANGED, "second");
    let mut plan = git_engine::build_rebase_plan(
        fixture.path.to_str().unwrap(),
        &fixture.head.to_string(),
        &head.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 1);
    let message = format!("reworded\n{}", "x".repeat(LARGE_REBASE_PLAN_BYTES));
    plan.steps[0].action = RebaseAction::Reword;
    plan.steps[0].message = Some(message.clone());
    let plan_json = serde_json::to_string(&plan).unwrap();
    assert!(plan_json.len() > LARGE_REBASE_PLAN_BYTES);
    let input = fixture.path.join("large-rebase-plan.json");
    fs::write(&input, &plan_json).unwrap();

    let (parse_exit, parsed) =
        json_in(&fixture.path, ["git", "rebase", "parse", "--input-file", input.to_str().unwrap()]);
    assert_eq!(parse_exit, 0, "{parsed}");
    assert_eq!(parsed["result"], serde_json::to_value(&plan).unwrap());

    let mut child = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&fixture.path)
        .args(["--json", "git", "rebase", "execute", "--input-file", "-", "--yes"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(plan_json.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    let executed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0), "{executed}");
    assert_eq!(executed["result"]["appliedStepCount"], 1);
    assert_eq!(fixture.repo.head().unwrap().peel_to_commit().unwrap().message().unwrap(), message);
}

#[test]
fn rebase_plan_file_input_refuses_data_over_the_bound() {
    let fixture = common::repository();
    let input = fixture.temp.path().join("oversized-rebase-plan.json");
    fs::File::create(&input).unwrap().set_len(OVERSIZED_REBASE_PLAN_BYTES).unwrap();
    for (command, yes) in [("parse", false), ("execute", true)] {
        let mut arguments = vec!["git", "rebase", command, "--input-file", input.to_str().unwrap()];
        if yes {
            arguments.push("--yes");
        }
        let (exit, reply) = json_in(&fixture.path, arguments);
        assert_eq!(exit, 2, "{reply}");
        common::assert_failure(&reply, "validation", "invalid_input");
        assert!(reply["message"].as_str().unwrap().contains("command limit"));
    }
}

#[test]
fn rebase_conflict_resolves_merged_hunk_and_continues_plan() {
    let fixture = common::repository();
    configure_committer(&fixture);
    commit(&fixture, "first\n", "first");
    let head = commit(&fixture, "second\n", "second");
    let mut plan: RebasePlan = git_engine::build_rebase_plan(
        fixture.path.to_str().unwrap(),
        &fixture.head.to_string(),
        &head.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 2);
    plan.steps[0].action = RebaseAction::Drop;
    let plan_json = serde_json::to_string(&plan).unwrap();
    let (execute_exit, conflict) =
        json_in(&fixture.path, ["git", "rebase", "execute", &plan_json, "--yes"]);
    assert_eq!(execute_exit, 5, "{conflict}");
    let (recovery_exit, recovery) = json_in(&fixture.path, ["rebase", "recoveries"]);
    assert_eq!(recovery_exit, 0, "{recovery}");
    let entries = recovery["result"]["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let pause = &entries[0]["value"]["execution"]["pause"];
    assert_eq!(entries[0]["kind"], "available");
    let sequencer = Path::new(pause["sequencerPath"].as_str().unwrap());
    let resolution = json!([{
        "path": TRACKED,
        "choice": {"kind": "merged", "content": RESOLVED.as_bytes()}
    }])
    .to_string();
    let (resolve_exit, resolved) =
        json_in(sequencer, ["git", "conflicts", "resolve-plan", &resolution, "--yes"]);
    assert_eq!(resolve_exit, 0, "{resolved}");
    assert_eq!(resolved["result"], Value::Null);
    let pause_json = pause.to_string();
    let (continue_exit, continued) =
        json_in(&fixture.path, ["git", "rebase", "continue-plan", &pause_json, "--yes"]);
    assert_eq!(continue_exit, 0, "{continued}");
    assert!(continued["result"]["pause"].is_null());
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), RESOLVED);
}

#[test]
fn conflict_plan_from_subdirectory_reads_large_merged_content_file() {
    let fixture = common::repository();
    let original = (0..30).map(|index| format!("line {index}\n")).collect::<String>();
    let base = commit(&fixture, &original, "base");
    let base_commit = fixture.repo.find_commit(base).unwrap();
    fixture.repo.branch("ours", &base_commit, false).unwrap();
    fixture.repo.branch("theirs", &base_commit, false).unwrap();
    checkout(&fixture, "ours");
    let ours = original.replace("line 2\n", "ours 2\n").replace("line 25\n", "ours 25\n");
    commit(&fixture, &ours, "ours");
    checkout(&fixture, "theirs");
    let theirs = original.replace("line 2\n", "theirs 2\n").replace("line 25\n", "theirs 25\n");
    let theirs_oid = commit(&fixture, &theirs, "theirs");
    checkout(&fixture, "ours");
    let annotated = fixture.repo.find_annotated_commit(theirs_oid).unwrap();
    fixture.repo.merge(&[&annotated], None, None).unwrap();
    let subdirectory = fixture.path.join("nested");
    fs::create_dir(&subdirectory).unwrap();
    let (list_exit, list) = json_from_directory(&subdirectory, &["conflicts", "list"]);
    assert_eq!(list_exit, 0, "{list}");
    let conflicts = list["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["hunks"].as_array().unwrap().len(), 2);
    let merged = format!(
        "{}{}\n",
        original.replace("line 2\n", "ours 2\n").replace("line 25\n", "theirs 25\n"),
        "x".repeat(LARGE_INPUT_BYTES)
    );
    let plan = json!([{
        "path": conflicts[0]["path"],
        "choice": {"kind": "merged", "content": merged.as_bytes()}
    }])
    .to_string();
    assert!(plan.len() > LARGE_INPUT_BYTES);
    let input = fixture.temp.path().join("resolve-plan.json");
    fs::write(&input, plan).unwrap();
    let (resolve_exit, resolved) = json_from_directory(
        &subdirectory,
        &["git", "conflicts", "resolve-plan", "--input-file", input.to_str().unwrap(), "--yes"],
    );
    assert_eq!(resolve_exit, 0, "{resolved}");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), merged);
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(!index.has_conflicts());
}

#[test]
fn branch_hygiene_remove_and_undo_preserve_backup_receipts() {
    let fixture = common::repository();
    let head = fixture.repo.find_commit(fixture.head).unwrap();
    let branch = fixture.repo.branch("landed", &head, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked_path = fixture.temp.path().join("landed-worktree");
    fixture.repo.worktree("landed", &linked_path, Some(&options)).unwrap();
    commit(&fixture, CHANGED, "advance base past landed branch");
    let (report_exit, report) = json_in(&fixture.path, ["branch", "hygiene"]);
    assert_eq!(report_exit, 0, "{report}");
    let entries = report["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let request = json!({
        "branchName": "landed",
        "observedTipOid": entries[0]["tipOid"],
        "observedVerdict": entries[0]["verdict"]
    })
    .to_string();
    let (remove_exit, removed) =
        json_in(&fixture.path, ["branch", "hygiene", "remove", "HEAD", &request, "--yes"]);
    assert_eq!(remove_exit, 0, "{removed}");
    assert_eq!(removed["result"]["branchName"], "landed");
    assert!(removed["result"]["backupRef"].as_str().unwrap().contains("landed"));
    assert_eq!(removed["result"]["removedWorktreePath"], linked_path.to_str().unwrap());
    assert!(!linked_path.exists());
    assert!(fixture.repo.find_branch("landed", git2::BranchType::Local).is_err());
    let (undo_exit, undone) =
        json_in(&fixture.path, ["branch", "hygiene", "undo", "landed", "--yes"]);
    assert_eq!(undo_exit, 0, "{undone}");
    assert_eq!(undone["result"]["restoredTipOid"], fixture.head.to_string());
    assert!(fixture.repo.find_branch("landed", git2::BranchType::Local).is_ok());
}

#[test]
fn branch_hygiene_remove_and_undo_reject_parent_flags_without_mutating() {
    let fixture = common::repository();
    let head = fixture.repo.find_commit(fixture.head).unwrap();
    let branch = fixture.repo.branch("landed", &head, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked_path = fixture.temp.path().join("landed-worktree");
    fixture.repo.worktree("landed", &linked_path, Some(&options)).unwrap();
    commit(&fixture, CHANGED, "advance base past landed branch");
    let (_, report) = json_in(&fixture.path, ["branch", "hygiene"]);
    let entries = report["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let request = json!({
        "branchName": "landed",
        "observedTipOid": entries[0]["tipOid"],
        "observedVerdict": entries[0]["verdict"]
    })
    .to_string();
    let flags: [&[&str]; 3] = [&["--base", "HEAD"], &["--cleanup"], &["--cleanup", "--dry-run"]];
    for flag in &flags {
        let mut args = vec!["branch", "hygiene"];
        args.extend_from_slice(flag);
        args.extend(["remove", "HEAD", &request, "--yes"]);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, 2, "{reply}");
        common::assert_failure(&reply, "validation", "invalid_input");
        assert!(linked_path.exists());
        assert!(fixture.repo.find_branch("landed", git2::BranchType::Local).is_ok());
    }
    let (exit, removed) =
        json_in(&fixture.path, ["branch", "hygiene", "remove", "HEAD", &request, "--yes"]);
    assert_eq!(exit, 0, "{removed}");
    assert!(!linked_path.exists());
    for flag in &flags {
        let mut args = vec!["branch", "hygiene"];
        args.extend_from_slice(flag);
        args.extend(["undo", "landed", "--yes"]);
        let (exit, reply) = json_in(&fixture.path, args);
        assert_eq!(exit, 2, "{reply}");
        common::assert_failure(&reply, "validation", "invalid_input");
        assert!(fixture.repo.find_branch("landed", git2::BranchType::Local).is_err());
    }
}
