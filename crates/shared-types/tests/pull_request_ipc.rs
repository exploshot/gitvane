use std::collections::HashSet;

use shared_types::{
    NormalizedPullRequest, PrCacheFreshness, PrPageResponse, PrQueryState, PrReviewDecision,
    PrStaleReason, PrSyncStatus, PrSyncSummary, PrTeamMembershipStatus,
    PrTeamMembershipUnavailableReason, PullRequestDisplay, PullRequestLabelDisplay,
    PullRequestMergeability, PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
    PullRequestReviewerDisplayState,
};

fn sample_normalized_pr(number: i32) -> NormalizedPullRequest {
    NormalizedPullRequest {
        id: "0123456789abcdef0123456789abcdef".to_string(),
        provider_repository_id: "fedcba9876543210fedcba9876543210".to_string(),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("Title {number}"),
        state: PrQueryState::Open,
        head_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
        fetched_at: 1_700_000_000,
        base_oid: Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string()),
        author: Some("author-alice".to_string()),
        labels: Some(vec!["label-core".to_string()]),
        review_decision: Some(PrReviewDecision::Approved),
        provider_updated_at: Some(1_700_000_100),

        display: Default::default(),
    }
}

const SAMPLE_PROVIDER_ACCOUNT_ID: &str = "0123456789abcdef0123456789abcdef";
const SAMPLE_REFRESH_FAILURE: &str = "github rate limited";

fn sample_page_response(count: usize) -> PrPageResponse {
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        items.push(sample_normalized_pr(i as i32 + 1));
    }
    PrPageResponse {
        items,
        page: 0,
        limit: 100,
        returned: count,
        truncated: false,
        freshness: PrCacheFreshness::Fresh { fetched_at: 1_700_000_000 },
        provider_account_id: SAMPLE_PROVIDER_ACCOUNT_ID.to_string(),
        needs_fact_refresh: false,
    }
}

fn freshness_kind(freshness: &PrCacheFreshness) -> &'static str {
    match freshness {
        PrCacheFreshness::Fresh { .. } => "fresh",
        PrCacheFreshness::Stale { .. } => "stale",
        PrCacheFreshness::Offline => "offline",
    }
}

fn sync_summary_kind(summary: &PrSyncSummary) -> &'static str {
    match summary {
        PrSyncSummary::Synced { .. } => "synced",
        PrSyncSummary::Unsupported => "unsupported",
    }
}

#[test]
fn a_freshness_dto_round_trips_through_json() {
    let variants = [
        PrCacheFreshness::Fresh { fetched_at: 1_700_000_000 },
        PrCacheFreshness::Stale {
            fetched_at: Some(1_700_000_123),
            reason: PrStaleReason::Authentication,
        },
        PrCacheFreshness::Stale { fetched_at: None, reason: PrStaleReason::RefreshInProgress },
        PrCacheFreshness::Offline,
    ];
    const EXPECTED_FRESHNESS_COUNT: usize = 4;
    assert_eq!(variants.len(), EXPECTED_FRESHNESS_COUNT);
    let kinds: HashSet<&str> = variants.iter().map(freshness_kind).collect();
    const EXPECTED_FRESHNESS_KIND_COUNT: usize = 3;
    assert_eq!(kinds.len(), EXPECTED_FRESHNESS_KIND_COUNT);

    for variant in &variants {
        let serialized = serde_json::to_string(variant).expect("serialize freshness");
        let deserialized: PrCacheFreshness =
            serde_json::from_str(&serialized).expect("deserialize freshness");
        assert_eq!(deserialized, *variant);
    }

    let wire_stale = serde_json::to_string(&PrCacheFreshness::Stale {
        fetched_at: Some(1_700_000_123),
        reason: PrStaleReason::Authentication,
    })
    .expect("serialize wire stale");
    assert!(wire_stale.contains("\"kind\":\"stale\""));
    assert!(wire_stale.contains("\"fetchedAt\":1700000123"));
    assert!(wire_stale.contains("\"reason\":\"authentication\""));

    let wire_fresh = serde_json::to_string(&PrCacheFreshness::Fresh { fetched_at: 1_700_000_000 })
        .expect("serialize wire fresh");
    assert!(wire_fresh.contains("\"kind\":\"fresh\""));
    assert!(wire_fresh.contains("\"fetchedAt\":1700000000"));
}

#[test]
fn a_sync_summary_round_trips_through_json() {
    let variants = [
        PrSyncSummary::Synced {
            pages_walked: 3,
            status: PrSyncStatus::Complete,
            provider_account_id: SAMPLE_PROVIDER_ACCOUNT_ID.to_string(),
            team_membership: PrTeamMembershipStatus::Refreshed { teams: 2 },
            skipped: 0,
        },
        PrSyncSummary::Synced {
            pages_walked: 1,
            status: PrSyncStatus::Partial,
            provider_account_id: SAMPLE_PROVIDER_ACCOUNT_ID.to_string(),
            team_membership: PrTeamMembershipStatus::Current {
                teams: 2,
                refreshed_at: 1_700_000_000,
            },
            skipped: 1,
        },
        PrSyncSummary::Synced {
            pages_walked: 0,
            status: PrSyncStatus::Failed,
            provider_account_id: SAMPLE_PROVIDER_ACCOUNT_ID.to_string(),
            team_membership: PrTeamMembershipStatus::RefreshFailed {
                detail: SAMPLE_REFRESH_FAILURE.to_string(),
            },
            skipped: 7,
        },
        PrSyncSummary::Unsupported,
    ];
    const EXPECTED_SUMMARY_COUNT: usize = 4;
    assert_eq!(variants.len(), EXPECTED_SUMMARY_COUNT);
    let kinds: HashSet<&str> = variants.iter().map(sync_summary_kind).collect();
    const EXPECTED_SUMMARY_KIND_COUNT: usize = 2;
    assert_eq!(kinds.len(), EXPECTED_SUMMARY_KIND_COUNT);

    for variant in &variants {
        let serialized = serde_json::to_string(variant).expect("serialize summary");
        let deserialized: PrSyncSummary =
            serde_json::from_str(&serialized).expect("deserialize summary");
        assert_eq!(deserialized, *variant);
    }

    let wire_synced = serde_json::to_string(&PrSyncSummary::Synced {
        pages_walked: 5,
        status: PrSyncStatus::Complete,
        provider_account_id: SAMPLE_PROVIDER_ACCOUNT_ID.to_string(),
        team_membership: PrTeamMembershipStatus::Unavailable {
            reason: PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
        },
        skipped: 2,
    })
    .expect("serialize wire synced");
    assert!(wire_synced.contains("\"skipped\":2"));
    assert!(wire_synced.contains("\"kind\":\"synced\""));
    assert!(wire_synced.contains("\"pagesWalked\":5"));
    assert!(wire_synced.contains("\"status\":\"complete\""));
    assert!(
        wire_synced.contains(&format!("\"providerAccountId\":\"{SAMPLE_PROVIDER_ACCOUNT_ID}\""))
    );
    assert!(wire_synced.contains(
        "\"teamMembership\":{\"kind\":\"unavailable\",\"reason\":\"credentialNotAuthorized\"}"
    ));
    let wire_current = serde_json::to_string(&PrTeamMembershipStatus::Current {
        teams: 2,
        refreshed_at: 1_700_000_000,
    })
    .expect("serialize current team membership");
    assert_eq!(wire_current, "{\"kind\":\"current\",\"teams\":2,\"refreshedAt\":1700000000}");
    let wire_failed = serde_json::to_string(&PrTeamMembershipStatus::RefreshFailed {
        detail: SAMPLE_REFRESH_FAILURE.to_string(),
    })
    .expect("serialize failed team membership");
    assert_eq!(
        wire_failed,
        format!("{{\"kind\":\"refreshFailed\",\"detail\":\"{SAMPLE_REFRESH_FAILURE}\"}}")
    );
}

#[test]
fn a_page_response_round_trips_through_json() {
    const EXPECTED_ITEM_COUNT: usize = 3;
    let response = sample_page_response(EXPECTED_ITEM_COUNT);
    assert_eq!(response.items.len(), EXPECTED_ITEM_COUNT);

    let serialized = serde_json::to_string(&response).expect("serialize page response");
    let deserialized: PrPageResponse =
        serde_json::from_str(&serialized).expect("deserialize page response");
    assert_eq!(deserialized, response);
    assert_eq!(deserialized.items.len(), EXPECTED_ITEM_COUNT);
}

#[test]
fn provider_display_fields_and_unavailable_values_round_trip_through_ipc() {
    let mut populated = sample_normalized_pr(1);
    populated.display = PullRequestDisplay {
        draft: Some(true),
        head_branch: Some("feature/cache".to_owned()),
        base_branch: Some("main".to_owned()),
        ci_rollup: Some("success".to_owned()),
        ci_success_count: Some(3),
        ci_failure_count: Some(0),
        ci_pending_count: Some(1),
        reviewers: Some(vec![PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: "reviewer".to_owned(),
            avatar_url: Some("https://example.com/reviewer.png".to_owned()),
            state: Some(PullRequestReviewerDisplayState::Approved),
        }]),
        assignees: None,
        comment_count: Some(4),
        additions: Some(12),
        deletions: Some(3),
        changed_file_count: Some(2),
        labels: Some(vec![PullRequestLabelDisplay {
            name: "ready".to_owned(),
            color: Some("#abcdef".to_owned()),
        }]),
        description: Some("Review this change".to_owned()),
        stack_position: Some(2),
        stack_size: Some(3),
        stack_name: None,
        created_at: Some(1_700_000_000),
        closed_at: None,
        mergeability: Some(PullRequestMergeability::Conflicting),
    };
    let unavailable = sample_normalized_pr(2);
    let population = [populated.clone(), unavailable.clone()];
    assert_eq!(population.len(), 2);
    let raw = serde_json::to_string(&population).expect("serialize provider display");
    let decoded: Vec<NormalizedPullRequest> =
        serde_json::from_str(&raw).expect("deserialize provider display");
    assert_eq!(decoded.len(), population.len());
    assert_eq!(decoded[0], populated);
    assert_eq!(decoded[1], unavailable);
    assert_eq!(decoded[1].display, PullRequestDisplay::default());
}

#[test]
fn reviewer_display_kind_round_trips_and_old_cached_identity_is_unavailable() {
    let reviewers = [
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: "platform".to_owned(),
            avatar_url: None,
            state: None,
        },
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::Team),
            login: "platform".to_owned(),
            avatar_url: None,
            state: None,
        },
    ];
    let encoded = serde_json::to_value(&reviewers).expect("reviewer display wire value");
    let decoded: Vec<PullRequestReviewerDisplay> =
        serde_json::from_value(encoded).expect("reviewer display wire decode");
    let population = decoded.len();
    assert!(population >= 2);
    assert_eq!(population, reviewers.len());
    assert_eq!(decoded[0].kind, Some(PullRequestReviewerDisplayKind::User));
    assert_eq!(decoded[1].kind, Some(PullRequestReviewerDisplayKind::Team));
    assert_eq!(decoded.as_slice(), reviewers.as_slice());

    let old: PullRequestReviewerDisplay =
        serde_json::from_str(r#"{"login":"platform","avatarUrl":null}"#)
            .expect("old reviewer display decode");
    assert_eq!(old.kind, None);
}

#[test]
fn an_unknown_field_on_a_page_response_is_refused() {
    let response = sample_page_response(1);
    let serialized = serde_json::to_string(&response).expect("serialize page response");
    let mut json_obj: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&serialized).expect("parse json map");
    json_obj.insert("unexpectedAdditionalField".to_string(), serde_json::Value::Bool(true));
    let corrupted = serde_json::to_string(&json_obj).expect("serialize corrupted payload");

    let result = serde_json::from_str::<PrPageResponse>(&corrupted);
    assert!(result.is_err());
    let err_string = result.unwrap_err().to_string();
    assert!(err_string.contains("unknown field `unexpectedAdditionalField`"));
}

fn stale_reason_wire_value(reason: PrStaleReason) -> &'static str {
    match reason {
        PrStaleReason::RefreshInProgress => "refreshInProgress",
        PrStaleReason::RefreshStalled => "refreshStalled",
        PrStaleReason::Expired => "expired",
        PrStaleReason::Authentication => "authentication",
        PrStaleReason::RateLimited => "rateLimited",
        PrStaleReason::Provider => "provider",
        PrStaleReason::InvalidPage => "invalidPage",
        PrStaleReason::PageCap => "pageCap",
    }
}

#[test]
fn every_stale_reason_variant_serializes_distinctly() {
    let variants = [
        PrStaleReason::RefreshInProgress,
        PrStaleReason::RefreshStalled,
        PrStaleReason::Expired,
        PrStaleReason::Authentication,
        PrStaleReason::RateLimited,
        PrStaleReason::Provider,
        PrStaleReason::InvalidPage,
        PrStaleReason::PageCap,
    ];
    const EXPECTED_VARIANT_COUNT: usize = 8;
    assert_eq!(variants.len(), EXPECTED_VARIANT_COUNT);

    let mut distinct_serialized = HashSet::new();
    for variant in &variants {
        let serialized = serde_json::to_string(variant).expect("serialize variant");
        assert_eq!(serialized, format!("\"{}\"", stale_reason_wire_value(*variant)));
        let inserted = distinct_serialized.insert(serialized);
        assert!(inserted);
    }
    assert_eq!(distinct_serialized.len(), EXPECTED_VARIANT_COUNT);
}
