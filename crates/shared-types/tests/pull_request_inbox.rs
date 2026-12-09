use std::collections::HashSet;

use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::{
    PR_INBOX_CHANGED_EVENT, PrInboxAccountPollInterval, PrInboxChangedEvent,
    PrInboxChangedRepository, PrInboxProviderFailure, PrInboxStaleReason,
};
use shared_types::{
    ConditionalValidatorRecord, MAX_CONDITIONAL_VALIDATOR_BYTES, NormalizedPullRequest,
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxFilter, PrInboxLastUsedFilter,
    PrInboxPage, PrInboxPollOutcome, PrInboxRow, PrInboxSyncSummary, PrQuery, PrQueryState,
    PrTeamMembershipStatus, PrTeamMembershipUnavailableReason, SavedPrInboxFilterDto,
    SavedPrViewOrigin,
};

const CONNECTION_ID: &str = "connection-1";
const PROVIDER_ACCOUNT_ID: &str = "0123456789abcdef0123456789abcdef";
const PROVIDER_FAILURE_CODE: &str = "provider_response";
const PROVIDER_FAILURE_MESSAGE: &str = "Provider temporarily unavailable";
const PROVIDER_FAILURE_STATUS: u16 = 503;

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
        team_membership: None,
    }
}

fn state_kind(state: &PrInboxAccountState) -> &'static str {
    match state {
        PrInboxAccountState::NeverSynced => "neverSynced",
        PrInboxAccountState::Partial => "partial",
        PrInboxAccountState::Complete => "complete",
        PrInboxAccountState::Truncated => "truncated",
        PrInboxAccountState::Failed { .. } => "failed",
        PrInboxAccountState::ReconnectRequired => "reconnectRequired",
        PrInboxAccountState::CredentialPending => "credentialPending",
    }
}

#[test]
fn every_account_state_round_trips_with_a_distinct_kind_tag() {
    let variants = [
        PrInboxAccountState::NeverSynced,
        PrInboxAccountState::Partial,
        PrInboxAccountState::Complete,
        PrInboxAccountState::Truncated,
        PrInboxAccountState::Failed { reason: PrInboxStaleReason::RateLimited { reset_at: None } },
        PrInboxAccountState::ReconnectRequired,
        PrInboxAccountState::CredentialPending,
    ];
    assert!(!variants.is_empty());
    let mut tags = HashSet::new();
    for variant in &variants {
        let serialized = serde_json::to_string(variant).expect("serialize state");
        assert!(serialized.contains(&format!("\"kind\":\"{}\"", state_kind(variant))));
        tags.insert(serialized.clone());
        let deserialized: PrInboxAccountState =
            serde_json::from_str(&serialized).expect("deserialize state");
        assert_eq!(deserialized, *variant);
    }
    assert_eq!(tags.len(), variants.len());

    let failed =
        serde_json::to_string(&PrInboxAccountState::Failed { reason: PrInboxStaleReason::PageCap })
            .expect("serialize failed");
    assert_eq!(failed, "{\"kind\":\"failed\",\"reason\":\"pageCap\"}");
}

#[test]
fn both_buckets_serialize_distinctly() {
    let buckets = [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested];
    const EXPECTED_BUCKET_COUNT: usize = 2;
    let wire: HashSet<String> = buckets
        .iter()
        .map(|bucket| serde_json::to_string(bucket).expect("serialize bucket"))
        .collect();
    assert_eq!(wire.len(), EXPECTED_BUCKET_COUNT);
    assert!(wire.contains("\"authored\""));
    assert!(wire.contains("\"reviewRequested\""));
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
fn an_unknown_field_on_an_inbox_row_is_refused() {
    let serialized = serde_json::to_string(&sample_row(1)).expect("serialize row");
    let mut object: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&serialized).expect("parse row");
    object.insert("unexpectedAdditionalField".to_string(), serde_json::Value::Bool(true));
    let corrupted = serde_json::to_string(&object).expect("serialize corrupted row");
    let error = serde_json::from_str::<PrInboxRow>(&corrupted).unwrap_err().to_string();
    assert!(error.contains("unknown field `unexpectedAdditionalField`"));
}

#[test]
fn sync_summary_and_poll_outcome_round_trip() {
    let summary = PrInboxSyncSummary {
        accounts: vec![PrInboxAccountStatus {
            connection_id: CONNECTION_ID.to_string(),
            provider_account_id: None,
            bucket: None,
            state: PrInboxAccountState::ReconnectRequired,
            last_complete_at: None,
            team_membership: None,
        }],
        changed: true,
    };
    const EXPECTED_SUMMARY_ACCOUNTS: usize = 1;
    assert_eq!(summary.accounts.len(), EXPECTED_SUMMARY_ACCOUNTS);
    let serialized = serde_json::to_string(&summary).expect("serialize summary");
    assert!(serialized.contains("\"providerAccountId\":null"));
    assert!(serialized.contains("\"bucket\":null"));
    let deserialized: PrInboxSyncSummary =
        serde_json::from_str(&serialized).expect("deserialize summary");
    assert_eq!(deserialized, summary);

    let outcome = PrInboxPollOutcome {
        changed: false,
        next_poll_after_seconds: 60,
        account_poll_intervals: vec![PrInboxAccountPollInterval {
            connection_id: CONNECTION_ID.to_string(),
            seconds: 120,
        }],
        changed_connection_ids: Vec::new(),
        changed_repositories: Vec::new(),
    };
    let wire = serde_json::to_string(&outcome).expect("serialize outcome");
    assert_eq!(
        wire,
        "{\"changed\":false,\"nextPollAfterSeconds\":60,\"accountPollIntervals\":[{\"connectionId\":\"connection-1\",\"seconds\":120}],\"changedConnectionIds\":[],\"changedRepositories\":[]}"
    );
    let back: PrInboxPollOutcome = serde_json::from_str(&wire).expect("deserialize outcome");
    assert_eq!(back, outcome);
}

#[test]
fn account_only_poll_outcome_names_the_changed_connection() {
    let outcome = PrInboxPollOutcome {
        changed: true,
        next_poll_after_seconds: 60,
        account_poll_intervals: Vec::new(),
        changed_connection_ids: vec![CONNECTION_ID.to_string()],
        changed_repositories: Vec::new(),
    };
    let wire = serde_json::to_value(&outcome).expect("serialize account-only outcome");
    assert_eq!(wire["changedConnectionIds"], serde_json::json!([CONNECTION_ID]));
    assert_eq!(wire["changedRepositories"], serde_json::json!([]));
    let back: PrInboxPollOutcome =
        serde_json::from_value(wire).expect("deserialize account-only outcome");
    assert_eq!(back, outcome);
}

#[test]
fn inbox_account_team_membership_outcomes_round_trip() {
    let outcomes = [
        PrTeamMembershipStatus::Current { teams: 2, refreshed_at: 1_700_000_200 },
        PrTeamMembershipStatus::RefreshFailed { detail: "offline".to_string() },
        PrTeamMembershipStatus::Unavailable {
            reason: PrTeamMembershipUnavailableReason::UnsupportedProvider,
        },
    ];
    const EXPECTED_OUTCOMES: usize = 3;
    assert_eq!(outcomes.len(), EXPECTED_OUTCOMES);
    for outcome in outcomes {
        let account = PrInboxAccountStatus {
            team_membership: Some(outcome.clone()),
            ..status(PrInboxBucket::ReviewRequested, PrInboxAccountState::Complete)
        };
        let encoded = serde_json::to_string(&account).expect("encode account");
        assert!(encoded.contains("\"teamMembership\""));
        let decoded: PrInboxAccountStatus = serde_json::from_str(&encoded).expect("decode account");
        assert_eq!(decoded.team_membership, Some(outcome));
    }
}

#[test]
fn inbox_account_status_decodes_a_payload_missing_team_membership() {
    let pre_ngg_388 = serde_json::json!({
        "connectionId": CONNECTION_ID,
        "providerAccountId": PROVIDER_ACCOUNT_ID,
        "bucket": "authored",
        "state": { "kind": "complete" },
        "lastCompleteAt": 1_700_000_200,
    });
    let decoded: PrInboxAccountStatus =
        serde_json::from_value(pre_ngg_388).expect("decode pre-NGG-388 account payload");
    assert_eq!(decoded.team_membership, None);
}

fn draft_filter() -> PrInboxFilter {
    PrInboxFilter {
        query: Some(PrQuery::And(vec![
            PrQuery::Label("needs-review".to_string()),
            PrQuery::Not(Box::new(PrQuery::Author("dependabot".to_string()))),
        ])),
        include_drafts: false,
    }
}

#[test]
fn a_saved_filter_and_the_last_used_filter_round_trip() {
    let saved = SavedPrInboxFilterDto {
        id: "filter-1".to_string(),
        name: "Needs review".to_string(),
        filter: draft_filter(),
        sort_order: 0,
        updated_at: 1_700_000_300,
        origin: SavedPrViewOrigin::Custom,
    };
    let wire = serde_json::to_string(&saved).expect("serialize saved filter");
    assert!(wire.contains("\"includeDrafts\":false"));
    let back: SavedPrInboxFilterDto = serde_json::from_str(&wire).expect("deserialize saved");
    assert_eq!(back, saved);

    let unsaved = PrInboxLastUsedFilter {
        bucket: PrInboxBucket::ReviewRequested,
        filter: draft_filter(),
        saved_filter_id: None,
        updated_at: 1_700_000_400,
    };
    let wire = serde_json::to_string(&unsaved).expect("serialize last used");
    assert!(wire.contains("\"savedFilterId\":null"));
    let back: PrInboxLastUsedFilter = serde_json::from_str(&wire).expect("deserialize last used");
    assert_eq!(back, unsaved);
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

#[test]
fn every_inbox_stale_reason_serializes_distinctly_including_offline() {
    let reasons = [
        PrInboxStaleReason::RefreshStalled,
        PrInboxStaleReason::Authentication,
        PrInboxStaleReason::RateLimited { reset_at: None },
        PrInboxStaleReason::Offline,
        PrInboxStaleReason::Provider(PrInboxProviderFailure {
            code: PROVIDER_FAILURE_CODE.to_string(),
            status_code: Some(PROVIDER_FAILURE_STATUS),
            message: PROVIDER_FAILURE_MESSAGE.to_string(),
        }),
        PrInboxStaleReason::InvalidPage,
        PrInboxStaleReason::PageCap,
    ];
    const EXPECTED_REASON_COUNT: usize = 7;
    assert_eq!(reasons.len(), EXPECTED_REASON_COUNT);
    let wire: HashSet<String> = reasons
        .iter()
        .map(|reason| serde_json::to_string(reason).expect("serialize reason"))
        .collect();
    assert_eq!(wire.len(), EXPECTED_REASON_COUNT);
    let offline =
        serde_json::to_string(&PrInboxAccountState::Failed { reason: PrInboxStaleReason::Offline })
            .expect("serialize offline");
    assert_eq!(offline, "{\"kind\":\"failed\",\"reason\":\"offline\"}");
}

#[test]
fn the_inbox_changed_event_names_the_changed_accounts() {
    let event = PrInboxChangedEvent {
        connection_ids: vec![CONNECTION_ID.to_string(), "connection-2".to_string()],
        repositories: vec![PrInboxChangedRepository {
            connection_id: CONNECTION_ID.to_string(),
            remote_id: "42".to_string(),
        }],
    };
    const EXPECTED_CHANGED_ACCOUNTS: usize = 2;
    assert_eq!(event.connection_ids.len(), EXPECTED_CHANGED_ACCOUNTS);
    assert_eq!(PR_INBOX_CHANGED_EVENT, "pr-inbox-changed");
    let wire = serde_json::to_string(&event).expect("serialize event");
    assert_eq!(
        wire,
        "{\"connectionIds\":[\"connection-1\",\"connection-2\"],\"repositories\":[{\"connectionId\":\"connection-1\",\"remoteId\":\"42\"}]}"
    );
    let back: PrInboxChangedEvent = serde_json::from_str(&wire).expect("deserialize event");
    assert_eq!(back, event);
}
