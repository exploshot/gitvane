use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::PrInboxStaleReason;
use shared_types::{
    ConditionalValidatorRecord, MAX_CONDITIONAL_VALIDATOR_BYTES, NormalizedPullRequest,
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxPage, PrInboxRow,
    PrQueryState,
};

const CONNECTION_ID: &str = "connection-1";
const PROVIDER_ACCOUNT_ID: &str = "0123456789abcdef0123456789abcdef";
fn sample_row(number: i32) -> PrInboxRow {
    PrInboxRow {
        ci_status: None,
        additions: None,
        deletions: None,
        changes_count: None,
        change_size_too_large: false,
        pull_request: NormalizedPullRequest {
            id: format!("pr-{number}"),
            provider_repository_id: "fedcba9876543210fedcba9876543210".to_string(),
            remote_pull_request_id: format!("remote-{number}"),
            number,
            title: format!("Title {number}"),
            state: PrQueryState::Open,
            head_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            fetched_at: 1_700_000_000,
            base_oid: None,
            author: Some("octocat".to_string()),
            labels: None,
            review_decision: None,
            provider_updated_at: Some(1_700_000_100),

            display: Default::default(),
        },
        is_draft: number % 2 == 0,
        connection_id: CONNECTION_ID.to_string(),
        provider_account_id: PROVIDER_ACCOUNT_ID.to_string(),
        provider_kind: ProviderKind::GitHub,
        provider_host: "github.com".to_string(),
        repository_remote_id: "1296269".to_string(),
        repository_full_path: "octocat/hello-world".to_string(),
    }
}

fn status(bucket: PrInboxBucket, state: PrInboxAccountState) -> PrInboxAccountStatus {
    PrInboxAccountStatus {
        connection_id: CONNECTION_ID.to_string(),
        provider_account_id: Some(PROVIDER_ACCOUNT_ID.to_string()),
        bucket: Some(bucket),
        state,
        last_complete_at: Some(1_700_000_200),
        failed_at: None,
        team_membership: None,
    }
}

#[test]
fn an_inbox_page_round_trips_through_json() {
    const EXPECTED_ROW_COUNT: usize = 3;
    const EXPECTED_ACCOUNT_COUNT: usize = 2;
    let page = PrInboxPage {
        bucket: PrInboxBucket::ReviewRequested,
        state_counts: Default::default(),
        items: (1..=EXPECTED_ROW_COUNT as i32).map(sample_row).collect(),
        authored_count: 4,
        review_requested_count: EXPECTED_ROW_COUNT,
        all_count: 5,
        truncated: false,
        accounts: vec![
            status(PrInboxBucket::Authored, PrInboxAccountState::Complete),
            status(
                PrInboxBucket::ReviewRequested,
                PrInboxAccountState::Failed { reason: PrInboxStaleReason::Authentication },
            ),
        ],
    };
    assert_eq!(page.items.len(), EXPECTED_ROW_COUNT);
    assert_eq!(page.accounts.len(), EXPECTED_ACCOUNT_COUNT);

    let serialized = serde_json::to_string(&page).expect("serialize page");
    assert!(serialized.contains("\"isDraft\":true"));
    assert!(serialized.contains("\"repositoryFullPath\":\"octocat/hello-world\""));
    assert!(serialized.contains("\"allCount\":5"));
    assert!(serialized.contains("\"reviewRequestedCount\":3"));
    let deserialized: PrInboxPage = serde_json::from_str(&serialized).expect("deserialize page");
    assert_eq!(deserialized, page);
    assert_eq!(deserialized.items.len(), EXPECTED_ROW_COUNT);
}

#[test]
fn inbox_account_status_decodes_a_payload_missing_team_membership() {
    let older_payload = serde_json::json!({
        "connectionId": CONNECTION_ID,
        "providerAccountId": PROVIDER_ACCOUNT_ID,
        "bucket": "authored",
        "state": { "kind": "complete" },
        "lastCompleteAt": 1_700_000_200,
    });
    let decoded: PrInboxAccountStatus =
        serde_json::from_value(older_payload).expect("decode older account payload");
    assert_eq!(decoded.team_membership, None);
}

#[test]
fn a_validator_record_round_trips_and_invalid_records_are_refused() {
    let scope = "github|https://api.github.com/|octocat";
    let key = "https://api.github.com/notifications?participating=true&per_page=1";
    let record = ConditionalValidatorRecord::new(
        scope.to_string(),
        key.to_string(),
        Some("W/\"abc\"".to_string()),
        Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
        1_700_000_500,
    )
    .expect("valid record");
    let wire = serde_json::to_string(&record).expect("serialize record");
    let back: ConditionalValidatorRecord = serde_json::from_str(&wire).expect("deserialize");
    assert_eq!(back, record);
    assert_eq!(back.request_key(), key);

    let oversized = "a".repeat(MAX_CONDITIONAL_VALIDATOR_BYTES + 1);
    let rejected = [
        ConditionalValidatorRecord::new(scope.into(), key.into(), None, None, 0),
        ConditionalValidatorRecord::new(String::new(), key.into(), Some("\"a\"".into()), None, 0),
        ConditionalValidatorRecord::new(
            scope.into(),
            "has space".into(),
            Some("\"a\"".into()),
            None,
            0,
        ),
        ConditionalValidatorRecord::new(scope.into(), key.into(), Some(oversized), None, 0),
        ConditionalValidatorRecord::new(scope.into(), key.into(), Some("\"a\nb\"".into()), None, 0),
        ConditionalValidatorRecord::new(
            scope.into(),
            key.into(),
            None,
            Some("line\nbreak".into()),
            0,
        ),
    ];
    const EXPECTED_REJECTED: usize = 6;
    assert_eq!(rejected.len(), EXPECTED_REJECTED);
    assert_eq!(rejected.iter().filter(|result| result.is_err()).count(), EXPECTED_REJECTED);

    let tampered = wire.replace(key, "tampered key");
    assert!(serde_json::from_str::<ConditionalValidatorRecord>(&tampered).is_err());
}
