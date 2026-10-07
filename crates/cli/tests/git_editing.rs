use crate::common::{self, gv_in, json_in};
use clap::Parser;
use gitvane_cli::{Cli, Command};
use serde_json::{Value, json};
use shared_types::{RebaseAction, RebasePlan};
use std::fs;
use std::path::Path;

const TRACKED: &str = common::TRACKED;
const CHANGED: &str = "two\n";
const RESOLVED: &str = "resolved\n";
const EXPECTED_IPC_COMMANDS: usize = 17;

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
        &["git", "patch", "apply", "patch", "--yes"],
        &["git", "patch", "from-commit", "HEAD"],
        &["git", "diff", "context", "{}"],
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
    assert_eq!(new_head.message(), Some("new message"));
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
fn conflict_plan_preserves_independent_hunk_choices() {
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
    let (list_exit, list) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(list_exit, 0, "{list}");
    let conflicts = list["result"]["data"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["hunks"].as_array().unwrap().len(), 2);
    let merged = original.replace("line 2\n", "ours 2\n").replace("line 25\n", "theirs 25\n");
    let plan = json!([{
        "path": TRACKED,
        "choice": {"kind": "merged", "content": merged.as_bytes()}
    }])
    .to_string();
    let (resolve_exit, resolved) =
        json_in(&fixture.path, ["git", "conflicts", "resolve-plan", &plan, "--yes"]);
    assert_eq!(resolve_exit, 0, "{resolved}");
    assert_eq!(fs::read_to_string(fixture.path.join(TRACKED)).unwrap(), merged);
    assert!(!fixture.repo.index().unwrap().has_conflicts());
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
