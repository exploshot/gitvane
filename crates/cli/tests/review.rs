use crate::common;

use common::assert_failure;
use serde_json::{Value, json};
use std::process::Command;

fn draft_payload() -> Value {
    json!({
        "id": "draft",
        "pullRequestId": "request",
        "localRepositoryId": "repository",
        "worktreeId": null,
        "baseOid": "base",
        "headOid": "head",
        "verdict": "commented",
        "body": "draft",
        "updatedAt": 1,
        "comments": []
    })
}

fn submission_payload() -> Value {
    json!({
        "reviewDraftId": "draft",
        "repository": {
            "connectionId": "connection",
            "remoteId": "remote",
            "fullPath": "owner/repository",
            "webUrl": "https://example.invalid/owner/repository",
            "canWrite": true
        },
        "number": 1
    })
}

fn assert_invalid_payload(
    fixture: &common::Fixture,
    command: &str,
    payload: &str,
    expected_location: &str,
    expected_shape: &str,
) {
    let data_dir = fixture.temp.path().join("app-data");
    let owner = store::open_app_sql_store(&data_dir).unwrap();
    crate::common::close_gui_owner(&owner, &data_dir);
    drop(owner);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["review", command, "--payload", payload, "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(2), "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains(expected_location), "{message}");
    assert!(message.contains(expected_shape), "{message}");
}

#[test]
fn missing_fields_name_the_required_field() {
    let fixture = common::repository();
    assert_invalid_payload(&fixture, "draft", "{}", "id", "missing field");
    assert_invalid_payload(&fixture, "submit", "{}", "reviewDraftId", "missing field");
}

#[test]
fn mistyped_fields_report_the_field_path_and_expected_type() {
    let fixture = common::repository();
    assert_invalid_payload(&fixture, "draft", r#"{"id":42}"#, "id:", "expected a string");
    assert_invalid_payload(
        &fixture,
        "submit",
        r#"{"reviewDraftId":42}"#,
        "reviewDraftId:",
        "expected a string",
    );
}

#[test]
fn nested_mistyped_fields_report_the_full_path() {
    let fixture = common::repository();
    let mut draft = draft_payload();
    draft["comments"] = json!([{"id": 42}]);
    assert_invalid_payload(
        &fixture,
        "draft",
        &draft.to_string(),
        "comments[0].id:",
        "expected a string",
    );
    let mut submission = submission_payload();
    submission["repository"]["connectionId"] = json!(42);
    assert_invalid_payload(
        &fixture,
        "submit",
        &submission.to_string(),
        "repository.connectionId:",
        "expected a string",
    );
}

#[test]
fn unknown_fields_name_the_rejected_field() {
    let fixture = common::repository();
    let mut draft = draft_payload();
    draft["surprise"] = json!(true);
    assert_invalid_payload(&fixture, "draft", &draft.to_string(), "surprise", "unknown field");
    let mut submission = submission_payload();
    submission["surprise"] = json!(true);
    assert_invalid_payload(
        &fixture,
        "submit",
        &submission.to_string(),
        "surprise",
        "unknown field",
    );
}

#[test]
fn invalid_enum_values_list_the_expected_variants() {
    let fixture = common::repository();
    let mut draft = draft_payload();
    draft["verdict"] = json!("APPROVED");
    assert_invalid_payload(&fixture, "draft", &draft.to_string(), "verdict:", "expected one of");
}

#[test]
fn malformed_json_keeps_the_serde_parse_error() {
    let fixture = common::repository();
    assert_invalid_payload(&fixture, "draft", r#"{"id": "#, "line 1 column", "EOF");
    assert_invalid_payload(&fixture, "submit", r#"{"reviewDraftId": "#, "line 1 column", "EOF");
}

#[test]
fn trailing_json_is_rejected() {
    let fixture = common::repository();
    let draft = format!("{} true", draft_payload());
    assert_invalid_payload(&fixture, "draft", &draft, "line 1 column", "trailing characters");
    let submission = format!("{} true", submission_payload());
    assert_invalid_payload(&fixture, "submit", &submission, "line 1 column", "trailing characters");
}

fn thread_comment(
    id: &str,
    thread_id: &str,
    body: &str,
) -> shared_types::provider::ProviderReviewComment {
    serde_json::from_value(json!({
        "id": id,
        "nodeId": null,
        "kind": null,
        "reviewId": null,
        "reviewState": null,
        "author": {"login": "reviewer", "kind": null},
        "authorAssociation": null,
        "body": body,
        "createdAt": "2026-01-01T00:00:00Z",
        "lastEditedAt": null,
        "path": "src/lib.rs",
        "line": 7,
        "startLine": null,
        "originalLine": null,
        "side": null,
        "diffHunk": null,
        "subject": null,
        "headOid": null,
        "threadId": thread_id,
        "resolved": false,
        "resolvedBy": null,
        "outdated": true,
        "collapsed": null,
        "minimized": null,
        "reactions": [],
        "permissions": null,
        "viewerCanResolve": null,
        "viewerCanReply": null
    }))
    .unwrap()
}

#[test]
fn provider_comment_lines_group_comments_per_thread() {
    let comments = [
        thread_comment("1", "thread-a", "first"),
        thread_comment("2", "thread-a", "reply"),
        thread_comment("3", "thread-b", "other"),
    ];
    let threads = shared_types::provider::ProviderReviewThread::group(&comments);
    assert!(!threads.is_empty());
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].comments.len(), 2);
    let lines = gitvane_cli::views::provider_comment_lines(&comments).unwrap();
    let headers = lines.iter().filter(|line| line.starts_with("src/lib.rs:7")).count();
    assert_eq!(headers, threads.len());
    assert_eq!(lines[0], "src/lib.rs:7\tunresolved\toutdated");
    assert_eq!(lines[1], "  reviewer\t2026-01-01T00:00:00Z");
    assert_eq!(lines[2], "    first");
    assert_eq!(lines[4], "    reply");
}
