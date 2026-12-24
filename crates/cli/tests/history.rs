use crate::common;

use common::{gv_in, json_in, repository};
use gitvane_cli::commands::history;
use shared_types::history_purge::{PurgeReport, RemoteRef};
use std::path::Path;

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
fn purge_finalize_prompt_escapes_terminal_control_in_id() {
    let prompt = history::finalize_prompt("ab\u{1b}[2Jcd");

    assert_eq!(
        prompt,
        "Finalize purge ab\\u{1b}[2Jcd? This cannot be undone and removes every saved discard and undo step in this repository, including anything they were keeping reachable.\n"
    );
    assert!(!prompt.contains('\u{1b}'));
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
fn non_tty_purge_requires_yes() {
    let fixture = repository();
    let output = gv_in(&fixture.path, ["history", "purge", "tracked.txt"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires --yes"));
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
