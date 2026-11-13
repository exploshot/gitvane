use shared_errors::Error;
use shared_types::{
    LocalPullRequestProjection, LocalPullRequestRevisionOid, LocalReviewThreadMutationOutcome,
    LocalReviewThreadRefusal,
};
use workspace_runtime::local_review_quality::thread_mutation_outcome as mutation_outcome;

const REVISION_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn updated() -> git_engine::LocalReviewThreadMutationOutcome {
    git_engine::LocalReviewThreadMutationOutcome::Updated {
        pull_request: git_engine::LocalPullRequest {
            id: git_engine::LocalPullRequestId::parse("fixture").expect("valid fixture id"),
            title: "Fixture".to_owned(),
            state: git_engine::LocalPullRequestState::Open,
            base_oid: REVISION_OID.to_owned(),
            head_oid: REVISION_OID.to_owned(),
            revision: 2,
            revision_oid: REVISION_OID.to_owned(),
            merge_oid: None,
        },
        thread: Box::new(git_engine::LocalReviewThread {
            id: "thread".to_owned(),
            anchor: shared_types::ReviewAnchor {
                file_path: "file.txt".to_owned(),
                side: shared_types::DiffSide::New,
                line_start: 1,
                line_end: 1,
                base_oid: REVISION_OID.to_owned(),
                head_oid: REVISION_OID.to_owned(),
                context_hash: REVISION_OID.to_owned(),
                target_hash: REVISION_OID.to_owned(),
            },
            anchor_outcome: git_engine::LocalReviewAnchorOutcome::Kept,
            comments: vec![],
            resolved: false,
        }),
    }
}

#[test]
fn committed_thread_mutation_survives_projection_failure() {
    let failure = Error::Store {
        operation: "fixture_projection_write",
        table: "local_pull_request_projection".to_owned(),
        detail: "forced after authoritative git update".to_owned(),
    };
    let outcome = mutation_outcome(updated(), |_| Err(failure));
    let LocalReviewThreadMutationOutcome::Updated { result } = outcome else {
        panic!("committed mutation must remain successful")
    };
    assert_eq!(result.revision_oid.as_str(), REVISION_OID);
    assert_eq!(result.thread.id, "thread");
    assert_eq!(
        result.projection_failure.as_ref().map(|failure| failure.operation.as_str()),
        Some("fixture_projection_write")
    );
    assert_eq!(
        result.projection_failure.as_ref().map(|failure| failure.table.as_str()),
        Some("local_pull_request_projection")
    );
    assert_eq!(
        result.projection_failure.as_ref().map(|failure| failure.detail.as_str()),
        Some("forced after authoritative git update")
    );
    assert_eq!(
        result.projection,
        LocalPullRequestProjection::RebuildPending {
            authoritative_revision_oid: LocalPullRequestRevisionOid::new(REVISION_OID),
        }
    );
}

#[test]
fn committed_thread_mutation_reports_current_projection_after_success() {
    let outcome = mutation_outcome(updated(), |_| Ok(()));
    assert!(matches!(
        outcome,
        LocalReviewThreadMutationOutcome::Updated { result }
            if result.projection == LocalPullRequestProjection::Current
                && result.projection_failure.is_none()
    ));
}

#[test]
fn refused_thread_mutation_never_publishes() {
    let outcome = mutation_outcome(
        git_engine::LocalReviewThreadMutationOutcome::Refused(
            git_engine::LocalReviewThreadRefusal::ThreadMissing,
        ),
        |_| -> Result<(), Error> { panic!("refusal must not publish") },
    );
    assert_eq!(
        outcome,
        LocalReviewThreadMutationOutcome::Refused {
            reason: LocalReviewThreadRefusal::ThreadMissing,
        }
    );
}

#[test]
fn review_thread_command_has_no_inline_test_module() {
    let syntax = syn::parse_file(include_str!("../src/local_review_thread_commands.rs"))
        .expect("review thread command source parses");
    let inline_test_modules = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Mod(module) => Some(module),
            _ => None,
        })
        .filter(|module| {
            module.attrs.iter().any(|attribute| {
                attribute.path().is_ident("cfg")
                    && matches!(&attribute.meta, syn::Meta::List(list) if list.tokens.to_string() == "test")
            })
        })
        .count();
    assert_eq!(inline_test_modules, 0);
}
