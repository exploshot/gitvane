use crate::common;

use clap::Parser;
use common::{gv_in, json_in, repository};
use gitvane_cli::{
    Cli,
    commands::{
        Command,
        history::{self, HistoryCommand},
    },
};
use serde_json::Value;
use shared_types::history_purge::{PurgeReport, RefScope, RemoteRef};
use std::io::Cursor;
use std::path::Path;

const OVERSIZED_REPLACE_TEXT_BYTES: usize = 1_048_577;
const CRLF_LITERAL_SECRET_CONTENT: &str = "literal-secret\n";
const CRLF_REGEX_SECRET_CONTENT: &str = "regex-secret42\n";
const CRLF_REPLACE_TEXT: &[u8] = b"literal-secret\r\nregex:regex-secret[0-9]+\r\n";
const CRLF_REPLACE_TEXT_FILE: &str = "replace-text.txt";
const EXPECTED_REDACTED_CRLF_BLOBS: u64 = 2;

#[test]
fn insights_size_json_reports_repository_scoped_blobs() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["insights", "size"]);
    let blobs = reply["result"]["data"]["blobs"].as_array().unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    assert!(!head.is_empty());
    assert!(blobs.len() >= head.len());
    assert_eq!(exit, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "insights.size");
    assert_eq!(reply["result"]["status"], "ready");
    assert_eq!(blobs[0]["path"], common::TRACKED);
}

#[test]
fn insights_size_json_excludes_remote_only_history_by_default() {
    let fixture = repository();
    std::fs::write(fixture.path.join("remote.bin"), b"remote only bytes").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("remote.bin")).unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let remote = fixture
        .repo
        .commit(None, &signature, &signature, "remote only", &tree, &[&parent])
        .unwrap();
    fixture.repo.reference("refs/remotes/origin/only", remote, false, "fixture").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["insights", "size"]);
    let blobs = reply["result"]["data"]["blobs"].as_array().unwrap();
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["status"], "ready");
    assert!(!blobs.is_empty());
    assert!(!blobs.iter().any(|blob| blob["path"] == "remote.bin"));
}

#[test]
fn insights_size_json_audits_each_explicit_ref() {
    let fixture = repository();
    let mut index = fixture.repo.index().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();

    std::fs::write(fixture.path.join("remote.bin"), b"remote only bytes").unwrap();
    index.add_path(Path::new("remote.bin")).unwrap();
    let remote_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let remote = fixture
        .repo
        .commit(None, &signature, &signature, "remote only", &remote_tree, &[&parent])
        .unwrap();
    fixture.repo.reference("refs/remotes/origin/only", remote, false, "fixture").unwrap();

    index.remove_path(Path::new("remote.bin")).unwrap();
    std::fs::write(fixture.path.join("custom.bin"), b"custom only bytes").unwrap();
    index.add_path(Path::new("custom.bin")).unwrap();
    let custom_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let custom = fixture
        .repo
        .commit(None, &signature, &signature, "custom only", &custom_tree, &[&parent])
        .unwrap();
    fixture.repo.reference("refs/custom/only", custom, false, "fixture").unwrap();

    let (exit, reply) = json_in(
        &fixture.path,
        ["insights", "size", "--ref", "refs/remotes/origin/only", "--ref", "refs/custom/only"],
    );
    let blobs = reply["result"]["data"]["blobs"].as_array().unwrap();
    assert!(blobs.len() >= 3);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["status"], "ready");
    assert!(blobs.iter().any(|blob| blob["path"] == "remote.bin"));
    assert!(blobs.iter().any(|blob| blob["path"] == "custom.bin"));
}

#[test]
fn insights_size_text_marks_scoped_blob_retained_at_another_head_path() {
    let fixture = repository();
    std::fs::write(fixture.path.join("old.bin"), b"shared retained blob").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("old.bin")).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let scoped = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "scoped path", &tree, &[&parent])
        .unwrap();
    fixture.repo.reference("refs/custom/audit", scoped, false, "fixture").unwrap();
    std::fs::remove_file(fixture.path.join("old.bin")).unwrap();
    index.remove_path(Path::new("old.bin")).unwrap();
    std::fs::write(fixture.path.join("new.bin"), b"shared retained blob").unwrap();
    index.add_path(Path::new("new.bin")).unwrap();
    let head_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let scoped_commit = fixture.repo.find_commit(scoped).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "head path", &head_tree, &[&scoped_commit])
        .unwrap();

    let output = gv_in(&fixture.path, ["insights", "size", "--ref", "refs/custom/audit"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.lines().any(|line| {
            line.contains("old.bin") && line.contains("retained at HEAD under another path")
        }),
        "{text}"
    );
    assert!(text.contains("Estimated recoverable bytes for listed unique blobs: 0"), "{text}");
}

#[test]
fn insights_size_json_marks_a_missing_repository_unavailable() {
    let fixture = repository();
    let missing = fixture.path.join("missing");
    let (exit, reply) = json_in(&missing, ["insights", "size"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["status"], "unavailable");
    assert_eq!(reply["result"]["data"]["reason"], "repository");
}

#[test]
fn insights_subcommands_keep_distinct_unavailable_shapes() {
    let fixture = repository();
    let missing = fixture.path.join("missing-insights");
    let (size_exit, size) = json_in(&missing, ["insights", "size"]);
    let (messages_exit, messages) = json_in(&missing, ["insights", "messages"]);

    assert_eq!(size_exit, 0);
    assert_eq!(size["command"], "insights.size");
    assert_eq!(size["result"]["status"], "unavailable");
    assert_eq!(size["result"]["data"]["reason"], "repository");
    assert_eq!(messages_exit, 0);
    assert_eq!(messages["command"], "insights.messages");
    assert_eq!(messages["result"]["availability"], "unavailable");
    assert_eq!(messages["result"]["unavailableReason"], "repository");
}

#[test]
fn history_confirmation_rejects_oversized_input_after_bounded_read() {
    let input_len = history::CONFIRMATION_MAX_BYTES + 4096;
    let mut input = Cursor::new(vec![b'x'; input_len]);

    let result = history::read_confirmation(&mut input);

    assert_eq!(input.position(), (history::CONFIRMATION_MAX_BYTES + 1) as u64);
    let failure = result.expect_err("oversized confirmation should be rejected");
    assert!(failure.message().contains("exceeds the input limit"));
}

#[test]
fn purge_finalize_prompt_escapes_terminal_control_in_id() {
    let prompt = history::finalize_prompt("ab\u{1b}[2Jcd");

    assert_eq!(prompt, "Finalize purge ab\\u{1b}[2Jcd? This cannot be undone.\n");
    assert!(!prompt.contains('\u{1b}'));
}

#[test]
fn history_tree_parses_every_action() {
    let cases: &[&[&str]] = &[
        &["gv", "history", "purge", ".env"],
        &["gv", "history", "purge-undo", "purge-id"],
        &["gv", "history", "purge-finalize", "purge-id"],
        &["gv", "history", "purges"],
    ];
    let mut parsed = 0;
    for case in cases {
        let arguments = case.iter().copied();
        let cli = Cli::try_parse_from(arguments).unwrap();
        assert!(matches!(cli.command, Command::History { .. }));
        parsed += 1;
    }
    assert_eq!(parsed, 4);
}

#[test]
fn purge_force_push_hint_shell_quotes_remote_arguments() {
    let report = PurgeReport {
        purge_id: "purge-1".to_owned(),
        plan_fingerprint: None,
        commits_scanned: 0,
        commits_rewritten: 0,
        commits_dropped: 0,
        blobs_removed: 0,
        removed_path_count: 0,
        removed_paths: Vec::new(),
        blobs_redacted: 0,
        refs_updated: Vec::new(),
        signatures_dropped: 0,
        remotes_containing: vec![RemoteRef {
            remote: "origin".to_owned(),
            branch: "evil;id;#".to_owned(),
            ref_name: "refs/remotes/origin/evil;id;#".to_owned(),
            old_remote_oid: "abc123".to_owned(),
        }],
    };

    let output = gitvane_cli::views::history_report(&report, true);

    assert!(
        output.contains("Force push: gv push 'origin' 'evil;id;#' --expected-remote-oid 'abc123'")
    );
}

#[test]
fn purge_options_preserve_explicit_ref_and_preview() {
    let cli = Cli::try_parse_from([
        "gv",
        "history",
        "purge",
        ".env",
        "--ref",
        "refs/heads/main",
        "--dry-run",
        "--keep-empty",
        "--add-to-gitignore",
    ])
    .unwrap();
    let Command::History {
        command: HistoryCommand::Purge { refs, dry_run, keep_empty, add_to_gitignore, paths, .. },
    } = cli.command
    else {
        panic!("expected history purge");
    };
    assert_eq!(paths.len(), 1);
    assert_eq!(refs.into_scope(), RefScope::Explicit { refs: vec!["refs/heads/main".to_owned()] });
    assert!(dry_run && keep_empty && add_to_gitignore);
}

#[test]
fn non_tty_purge_requires_yes() {
    let fixture = repository();
    let output = gv_in(&fixture.path, ["history", "purge", "tracked.txt"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires --yes"));
}

#[test]
fn history_purges_has_structured_result() {
    let fixture = repository();
    let (status, reply) = json_in(&fixture.path, ["history", "purges"]);
    assert_eq!(status, 0);
    assert_eq!(reply["command"], "history.purges");
    let result: &Value = &reply["result"];
    assert_eq!(result["operation"], "historyPurges");
    assert!(result["data"].as_array().is_some());
}

#[test]
fn purge_rejects_oversized_replace_text_file() {
    let fixture = repository();
    let replace_text = fixture.path.join("replace-text.txt");
    std::fs::write(&replace_text, vec![b'x'; OVERSIZED_REPLACE_TEXT_BYTES]).unwrap();
    let (status, reply) = json_in(
        &fixture.path,
        ["history", "purge", "tracked.txt", "--replace-text", replace_text.to_str().unwrap()],
    );
    assert_eq!(status, 2);
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "validation");
}

#[test]
fn purge_replace_text_matches_crlf_literal_and_regex_patterns() {
    let fixture = repository();
    std::fs::write(fixture.path.join(common::TRACKED), CRLF_LITERAL_SECRET_CONTENT).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "secrets", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
    std::fs::write(fixture.path.join(common::TRACKED), CRLF_REGEX_SECRET_CONTENT).unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "regex secret", &tree, &[&parent])
        .unwrap();
    let replace_text = fixture.path.join(CRLF_REPLACE_TEXT_FILE);
    std::fs::write(&replace_text, CRLF_REPLACE_TEXT).unwrap();
    drop(tree);
    drop(parent);
    drop(index);

    let (status, reply) = json_in(
        &fixture.path,
        [
            "history",
            "purge",
            "--replace-text",
            replace_text.to_str().expect("pattern file path is valid UTF-8"),
            "--dry-run",
        ],
    );

    assert_eq!(status, 0, "{reply}");
    assert!(
        reply["result"]["data"]["blobsRedacted"].as_u64().expect("redacted blob count is numeric")
            >= EXPECTED_REDACTED_CRLF_BLOBS
    );
}

#[test]
fn preview_reports_lfs_storage_limit_and_secret_rotation() {
    let fixture = repository();
    std::fs::write(fixture.path.join(".env"), "TOKEN=fixture\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(".env")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "secret", &tree, &[&parent]).unwrap();
    drop(tree);
    drop(parent);
    drop(index);

    let output = gv_in(&fixture.path, ["history", "purge", ".env", "--dry-run"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("LFS object storage is untouched"));
    assert!(text.contains("Rotate exposed secrets"));
}

#[test]
fn directory_argument_matches_files_beneath_it() {
    let fixture = repository();
    std::fs::create_dir(fixture.path.join("secrets")).unwrap();
    std::fs::write(fixture.path.join("secrets/.env"), "TOKEN=fixture\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("secrets/.env")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "secret", &tree, &[&parent]).unwrap();
    drop(tree);
    drop(parent);
    drop(index);

    let (status, reply) = json_in(&fixture.path, ["history", "purge", "secrets", "--dry-run"]);
    assert_eq!(status, 0, "{reply}");
    assert!(reply["result"]["data"]["commitsScanned"].as_u64().unwrap() > 0);
    assert!(reply["result"]["data"]["blobsRemoved"].as_u64().unwrap() > 0);
}

#[test]
fn purge_text_reports_bounded_escaped_paths_and_omits_empty_path_heading() {
    let mut report = PurgeReport {
        purge_id: "purge-paths".to_owned(),
        plan_fingerprint: None,
        commits_scanned: 1,
        commits_rewritten: 1,
        commits_dropped: 0,
        blobs_removed: 1,
        removed_path_count: 3,
        removed_paths: vec!["secret\n\t\r\u{1b}\u{202e}.env".to_owned()],
        blobs_redacted: 0,
        refs_updated: Vec::new(),
        signatures_dropped: 0,
        remotes_containing: Vec::new(),
    };
    let text = gitvane_cli::views::history_report(&report, true);
    assert!(
        text.contains("Matched paths\nsecret\\n\\t\\r\\u{1b}\\u{202e}.env\nand 2 more\n"),
        "{text}"
    );
    report.removed_paths.clear();
    report.removed_path_count = 0;
    let text = gitvane_cli::views::history_report(&report, true);
    assert!(!text.contains("Matched paths"), "{text}");
}
