use shared_errors::{Error, TeamDocumentRejection};
use shared_types::provider::ProviderReviewComment;
use workspace_runtime::team_thread_mirror::provider_threads;

const OVERSIZED_BODY_BYTES: usize = 1_048_577;

fn comment(thread: &str, body: &str) -> ProviderReviewComment {
    serde_json::from_value(serde_json::json!({
        "id": thread,
        "nodeId": null,
        "kind": null,
        "reviewId": null,
        "reviewState": null,
        "author": { "login": "reviewer", "kind": null },
        "authorAssociation": null,
        "body": body,
        "createdAt": "2026-01-01T00:00:00Z",
        "lastEditedAt": null,
        "path": null,
        "line": null,
        "startLine": null,
        "originalLine": null,
        "side": null,
        "diffHunk": null,
        "subject": null,
        "headOid": null,
        "threadId": thread,
        "resolved": null,
        "resolvedBy": null,
        "outdated": null,
        "collapsed": null,
        "minimized": null,
        "reactions": [],
        "permissions": null,
        "viewerCanResolve": null,
        "viewerCanReply": null
    }))
    .expect("comment fixture")
}

#[test]
fn oversized_thread_is_rejected() {
    let comments = [comment("t1", &"x".repeat(OVERSIZED_BODY_BYTES))];
    let error = provider_threads("github", &comments).expect_err("must refuse");
    assert!(matches!(error, Error::TeamDocument { reason: TeamDocumentRejection::ThreadTooLarge }));
}

#[test]
fn small_threads_are_kept() {
    let comments = [comment("t1", "ok"), comment("t2", "ok")];
    assert_eq!(provider_threads("github", &comments).expect("threads").len(), 2);
}
