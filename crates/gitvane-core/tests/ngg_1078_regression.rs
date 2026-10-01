use gitvane_core::review_drafts::save_review_draft_impl;
use gitvane_core::stack_convert::stack_with_import_to_dto;
use gitvane_core::stack_submission_sources::persist_observed_sources;
use shared_errors::{Error, Result, StackRejection};
use shared_types::DiffSide;
use shared_types::STACK_SCHEMA_VERSION;
use shared_types::review_draft_ipc::{
    AnchorStateDto, DraftCommentDto, ReviewDraftVerdictDto, SaveReviewDraftRequest,
};
use std::path::PathBuf;
use std::sync::OnceLock;
use store::{
    CommitOid, StackEdgeRecord, StackNodeRecord, StackProvenanceRecord,
    StackProviderBindingDetails, StackRecord, StoredProviderKind, StoredProviderRequestState,
};

const EXCESS_COMMENT_COUNT: usize = 1;
const INVALID_ID: &str = "invalid record id";
const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEWER_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const STACK_ID: &str = "stack-1078";
const REPOSITORY_IDENTITY: &str = "repository-1078";
const BRANCH: &str = "feature";
const TRUNK: &str = "main";
const INITIAL_TIMESTAMP: i64 = 1;
const SOURCE_TIMESTAMP: i64 = 2;
const COMMENT_LINE: i32 = 1;
const CHANGE_REQUEST_NUMBER: i64 = 1;
static INTERLEAVE_DATABASE_PATH: OnceLock<PathBuf> = OnceLock::new();

fn decode_after_newer_stack_write(stored: store::StackWithImport) -> Result<shared_types::Stack> {
    let database_path = INTERLEAVE_DATABASE_PATH.get().expect("interleave path");
    let mut connection = store::open_migrated(database_path)?;
    let mut newer = stored.stack.clone();
    newer.nodes[0].tip_oid = CommitOid::parse(NEWER_OID)?;
    newer.updated_at_unix_ms = SOURCE_TIMESTAMP;
    store::write_stack(&mut connection, &newer)?;
    stack_with_import_to_dto(stored)
}

#[tokio::test]
async fn oversized_draft_comments_are_refused_before_record_conversion() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let comment = DraftCommentDto {
        id: INVALID_ID.to_string(),
        review_draft_id: INVALID_ID.to_string(),
        path: "src/lib.rs".to_string(),
        side: DiffSide::New,
        line_start: COMMENT_LINE,
        line_end: COMMENT_LINE,
        context_hash: String::new(),
        body: String::new(),
        anchor_head_oid: OID.to_string(),
        anchor_state: AnchorStateDto::Fresh,
        updated_at: INITIAL_TIMESTAMP,
    };
    let comment_count = usize::try_from(store::MAX_DRAFT_COMMENTS_PER_DRAFT)
        .expect("comment ceiling")
        + EXCESS_COMMENT_COUNT;
    let request = SaveReviewDraftRequest {
        id: INVALID_ID.to_string(),
        pull_request_id: INVALID_ID.to_string(),
        local_repository_id: INVALID_ID.to_string(),
        worktree_id: None,
        base_oid: OID.to_string(),
        head_oid: OID.to_string(),
        verdict: ReviewDraftVerdictDto::Pending,
        body: String::new(),
        updated_at: INITIAL_TIMESTAMP,
        comments: vec![comment; comment_count],
    };

    let error = save_review_draft_impl(&sql, request).await.expect_err("oversized draft refused");
    match error {
        Error::Validation { reason } => {
            assert!(reason.contains("review draft comment count exceeds the store ceiling"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn source_persistence_refuses_a_stack_changed_after_its_read() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let oid = CommitOid::parse(OID).expect("oid");
    let initial = StackRecord {
        id: STACK_ID.to_string(),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: TRUNK.to_string(),
        schema_version: i32::try_from(STACK_SCHEMA_VERSION).expect("schema version"),
        provenance: StackProvenanceRecord::Native,
        nodes: vec![StackNodeRecord {
            branch_name: BRANCH.to_string(),
            tip_oid: oid.clone(),
            provider_binding: Some(StackProviderBindingDetails {
                provider: StoredProviderKind::GitHub,
                account_id: "account-1078".to_string(),
                remote_repository_id: "remote-1078".to_string(),
                source_repository_id: None,
                change_request_number: CHANGE_REQUEST_NUMBER,
                last_seen_head_oid: oid,
                target_branch: TRUNK.to_string(),
                state: StoredProviderRequestState::Open,
            }),
        }],
        edges: vec![StackEdgeRecord {
            child_branch: BRANCH.to_string(),
            parent_branch: TRUNK.to_string(),
            fork_oid: CommitOid::parse(OID).expect("fork oid"),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
        created_at_unix_ms: INITIAL_TIMESTAMP,
        updated_at_unix_ms: INITIAL_TIMESTAMP,
    };
    sql.write_stack(initial).await.expect("initial stack");
    let stored = sql
        .load_stack_with_import(STACK_ID.to_string(), REPOSITORY_IDENTITY.to_string())
        .await
        .expect("stack lookup")
        .expect("stack present");
    let stack = stack_with_import_to_dto(stored).expect("stack dto");
    let mut enriched = stack.clone();
    enriched.nodes[0].provider_binding.as_mut().expect("bound node").source_repository_id =
        Some("fork-1078".to_string());
    INTERLEAVE_DATABASE_PATH
        .set(store::sql_database_path(directory.path()))
        .expect("interleave path set");

    let error = persist_observed_sources(
        &sql,
        &stack,
        &enriched,
        decode_after_newer_stack_write,
        SOURCE_TIMESTAMP,
    )
    .await
    .expect_err("stale source update refused");
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
    ));
    let persisted = sql
        .load_stack_with_import(STACK_ID.to_string(), REPOSITORY_IDENTITY.to_string())
        .await
        .expect("latest stack lookup")
        .expect("latest stack present");
    assert_eq!(persisted.stack.nodes[0].tip_oid, CommitOid::parse(NEWER_OID).expect("new oid"));
    assert_eq!(
        persisted.stack.nodes[0].provider_binding.as_ref().expect("binding").source_repository_id,
        None
    );
}
