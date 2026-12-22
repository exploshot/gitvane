use crate::common::commit_path;
use crate::common::{self, gv_in, json_in};
use serde_json::{Value, json};
use shared_types::{RebaseAction, RebasePlan};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command as ProcessCommand;

const TRACKED: &str = common::TRACKED;
const CHANGED: &str = "two\n";
const RESOLVED: &str = "resolved\n";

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
    commit_path(&fixture.repo, TRACKED, content, message)
}

fn configure_committer(fixture: &common::Fixture) {
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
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
fn hunk_revert_undoes_one_committed_hunk_and_refuses_unknown_ids() {
    let (fixture, changed_count) = common::two_hunk_repository();
    let committed = fs::read_to_string(fixture.path.join(TRACKED)).unwrap();
    commit(&fixture, &committed, "two hunks");
    let range = "HEAD~1..HEAD";
    let (exit, listing) = json_in(&fixture.path, ["diff", "--range", range, "--hunks"]);
    assert_eq!(exit, 0, "{listing}");
    let hunks = listing["result"]["data"].as_array().unwrap();
    assert_eq!(hunks.len(), changed_count);
    let id = hunks[0]["id"].as_str().unwrap();
    let (unconfirmed, _) = json_in(&fixture.path, ["git", "hunk", "revert", id, "--range", range]);
    assert_eq!(unconfirmed, 2);
    let (other_range, refused) =
        json_in(&fixture.path, ["git", "hunk", "revert", id, "--range", "HEAD..HEAD", "--yes"]);
    assert_ne!(other_range, 0, "{refused}");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), committed);
    let (reverted, reply) =
        json_in(&fixture.path, ["git", "hunk", "revert", id, "--range", range, "--yes"]);
    assert_eq!(reverted, 0, "{reply}");
    let expected = committed.replace("changed 2\n", "line 2\n");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), expected);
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
