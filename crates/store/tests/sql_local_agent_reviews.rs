use diesel_migrations::MigrationHarness;
use shared_types::agent_runtime::AgentRunId;
use shared_types::local_agent_review::{
    LocalAgentReviewReport, LocalAgentSuggestion, LocalAgentSuggestionState,
};
use shared_types::{DiffSide, LocalPullRequestRevisionOid};
use store::{
    MIGRATIONS, get_local_agent_suggestion, list_local_agent_reviews, open_app_sql_store,
    save_local_agent_review, settle_and_carry_local_agent_suggestion,
    settle_local_agent_suggestion,
};

use crate::sql_support::{
    applied_migration_versions, open_in, revert_after, scratch, user_table_names,
};

const REPOSITORY: &str = "/fixture/repository";
const PULL_REQUEST: &str = "review-1";
const CREATED_AT: i64 = 1_700_000_000_000;
const EXPIRES_AT: i64 = CREATED_AT + 30 * 24 * 60 * 60 * 1000;
const RUN_BYTES: [u8; 16] = [3; 16];
const PREVIOUS_MIGRATION_VERSION: &str = "00000000000081";
const REVIEW_MIGRATION_VERSION: &str = "00000000000082";
const REVIEW_TABLES: [&str; 2] = ["local_agent_review_reports", "local_agent_review_suggestions"];

#[test]
fn local_agent_review_migration_82_is_gap_free_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), crate::sql_support::EMBEDDED_MIGRATION_COUNT);
    assert_eq!(applied, crate::sql_support::expected_migration_versions());
    revert_after(&mut connection, PREVIOUS_MIGRATION_VERSION);
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply local review migration");
    assert_eq!(applied.to_string(), REVIEW_MIGRATION_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() + REVIEW_TABLES.len());
    for table in REVIEW_TABLES {
        assert!(after.iter().any(|name| name == table));
    }
    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert local review migration");
    assert_eq!(reverted.to_string(), REVIEW_MIGRATION_VERSION);
    assert_eq!(user_table_names(&mut connection), before);
}

fn report() -> LocalAgentReviewReport {
    let run_id = AgentRunId::from_bytes(RUN_BYTES);
    let revision = LocalPullRequestRevisionOid::new("a".repeat(40));
    LocalAgentReviewReport {
        run_id,
        source_revision_oid: revision.clone(),
        dependency_audit: "mirror unavailable".to_owned(),
        api_audit: "changed signature".to_owned(),
        suggestions: vec![LocalAgentSuggestion {
            id: format!("{run_id}-0"),
            run_id,
            source_revision_oid: revision,
            file_path: "src/lib.rs".to_owned(),
            side: DiffSide::New,
            line: 2,
            body: "Review the signature".to_owned(),
            replacement: None,
            state: LocalAgentSuggestionState::Pending,
        }],
    }
}

#[tokio::test]
async fn settlement_carries_valid_suggestions_and_marks_changed_anchors_stale_atomically() {
    let directory = tempfile::tempdir().expect("directory");
    let mut original = report();
    let run_id = original.run_id;
    let accepted_id = original.suggestions[0].id.clone();
    let stale_id = format!("{run_id}-1");
    let valid_id = format!("{run_id}-2");
    let mut stale = original.suggestions[0].clone();
    stale.id = stale_id.clone();
    let mut valid = original.suggestions[0].clone();
    valid.id = valid_id;
    original.suggestions.extend([stale, valid]);
    let previous = original.source_revision_oid.as_str().to_owned();
    let next = "b".repeat(40);
    let store = open_app_sql_store(directory.path()).expect("store");
    save_local_agent_review(
        &store,
        REPOSITORY.to_owned(),
        PULL_REQUEST.to_owned(),
        original,
        CREATED_AT,
        EXPIRES_AT,
    )
    .await
    .expect("save");
    assert!(
        settle_and_carry_local_agent_suggestion(
            &store,
            run_id,
            accepted_id.clone(),
            previous.clone(),
            next.clone(),
            vec![stale_id]
        )
        .await
        .expect("carry")
    );
    assert!(
        !settle_and_carry_local_agent_suggestion(
            &store,
            run_id,
            accepted_id,
            previous,
            next.clone(),
            Vec::new()
        )
        .await
        .expect("stale carry")
    );
    store.close().await.expect("close owner");
    let reopened = open_app_sql_store(directory.path()).expect("reopened");
    let reports = list_local_agent_reviews(
        &reopened,
        REPOSITORY.to_owned(),
        PULL_REQUEST.to_owned(),
        CREATED_AT,
    )
    .await
    .expect("list");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].source_revision_oid.as_str(), next);
    assert_eq!(reports[0].suggestions[0].source_revision_oid.as_str(), next);
    assert!(matches!(&reports[0].suggestions[0].state, LocalAgentSuggestionState::Accepted));
    assert!(matches!(&reports[0].suggestions[1].state, LocalAgentSuggestionState::Stale));
    assert!(matches!(&reports[0].suggestions[2].state, LocalAgentSuggestionState::Pending));
}

#[tokio::test]
async fn pending_local_agent_suggestions_survive_reopen_and_expire_after_thirty_days() {
    let directory = tempfile::tempdir().expect("directory");
    let original = report();
    let id = original.suggestions[0].id.clone();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_local_agent_review(
        &store,
        REPOSITORY.to_owned(),
        PULL_REQUEST.to_owned(),
        original,
        CREATED_AT,
        EXPIRES_AT,
    )
    .await
    .expect("save");
    store.close().await.expect("close owner");
    let reopened = open_app_sql_store(directory.path()).expect("reopened");
    let listed = list_local_agent_reviews(
        &reopened,
        REPOSITORY.to_owned(),
        PULL_REQUEST.to_owned(),
        CREATED_AT,
    )
    .await
    .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].suggestions.len(), 1);
    assert!(matches!(&listed[0].suggestions[0].state, LocalAgentSuggestionState::Pending));
    assert!(settle_local_agent_suggestion(&reopened, id.clone(), false).await.expect("reject"));
    assert!(!settle_local_agent_suggestion(&reopened, id.clone(), true).await.expect("single use"));
    let settled = get_local_agent_suggestion(
        &reopened,
        REPOSITORY.to_owned(),
        PULL_REQUEST.to_owned(),
        id,
        CREATED_AT,
    )
    .await
    .expect("get")
    .expect("suggestion");
    assert!(matches!(settled.state, LocalAgentSuggestionState::Rejected));
    assert!(
        list_local_agent_reviews(
            &reopened,
            REPOSITORY.to_owned(),
            PULL_REQUEST.to_owned(),
            EXPIRES_AT
        )
        .await
        .expect("expired")
        .is_empty()
    );
}
