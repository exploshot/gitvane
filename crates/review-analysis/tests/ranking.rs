use review_analysis::{
    InboxCiUrgency, InboxRankingContext, InboxRankingInput, InboxRankingWeights,
    MAX_INBOX_ACCOUNT_STATUS_BYTES, MAX_INBOX_ACCOUNT_STATUSES, MAX_INBOX_LABEL_ALLOCATION_BYTES,
    MAX_INBOX_LABELS_PER_ROW, MAX_INBOX_ROW_BYTES, rank_pull_request_inbox,
};
use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::{PrInboxProviderFailure, PrInboxStaleReason};
use shared_types::{
    InboxRankingSignal, InboxSignalValue, NormalizedPullRequest, PrInboxAccountState,
    PrInboxAccountStatus, PrInboxRow, PrQueryState, PrTeamMembershipStatus,
};

const EVALUATED_AT: i64 = 2_000_000;
const SECONDS_PER_DAY: i64 = 86_400;
const FUTURE_AGE_DAYS: i64 = 2;

fn row(
    id: &str,
    account: &str,
    updated_at: Option<i64>,
    fetched_at: i64,
    draft: bool,
) -> PrInboxRow {
    PrInboxRow {
        ci_status: None,
        additions: None,
        deletions: None,
        changes_count: None,
        change_size_too_large: false,
        pull_request: NormalizedPullRequest {
            id: format!("internal-{id}"),
            provider_repository_id: "provider-repository".to_string(),
            remote_pull_request_id: id.to_string(),
            number: 1,
            title: format!("Pull request {id}"),
            state: PrQueryState::Open,
            head_oid: "1111111111111111111111111111111111111111".to_string(),
            fetched_at,
            base_oid: Some("0000000000000000000000000000000000000000".to_string()),
            author: Some("author".to_string()),
            labels: None,
            review_decision: None,
            provider_updated_at: updated_at,

            display: Default::default(),
        },
        is_draft: draft,
        connection_id: format!("connection-{account}"),
        provider_account_id: account.to_string(),
        provider_kind: ProviderKind::GitHub,
        provider_host: "github.com".to_string(),
        repository_remote_id: "repository".to_string(),
        repository_full_path: "owner/repository".to_string(),
    }
}

fn inputs(fetched_at: i64) -> Vec<InboxRankingInput> {
    vec![
        InboxRankingInput {
            row: row("3", "account-b", Some(EVALUATED_AT - 86_400), fetched_at, false),
            review_requested_from_me: Some(true),
            mentioned_me: Some(false),
            ci_urgency: Some(InboxCiUrgency::Failed),
            additions: Some(500),
            deletions: Some(1),
            configured_teammate_author: Some(true),
        },
        InboxRankingInput {
            row: row("1", "account-a", None, fetched_at, true),
            review_requested_from_me: None,
            mentioned_me: None,
            ci_urgency: None,
            additions: None,
            deletions: None,
            configured_teammate_author: None,
        },
        InboxRankingInput {
            row: row("2", "account-a", Some(EVALUATED_AT), fetched_at, false),
            review_requested_from_me: Some(false),
            mentioned_me: Some(true),
            ci_urgency: Some(InboxCiUrgency::Pending),
            additions: Some(10),
            deletions: Some(0),
            configured_teammate_author: Some(false),
        },
    ]
}

fn context() -> InboxRankingContext {
    InboxRankingContext {
        evaluated_at: EVALUATED_AT,
        weights: InboxRankingWeights::default(),
        accounts: Vec::new(),
        truncated: false,
    }
}

fn account_status() -> PrInboxAccountStatus {
    PrInboxAccountStatus {
        connection_id: "connection".to_string(),
        provider_account_id: Some("account".to_string()),
        bucket: None,
        state: PrInboxAccountState::NeverSynced,
        last_complete_at: None,
        team_membership: None,
    }
}

#[test]
fn ranking_rejects_oversized_account_status_count_with_empty_inbox() {
    let mut context = context();
    context.accounts = vec![account_status(); MAX_INBOX_ACCOUNT_STATUSES + 1];

    assert!(matches!(rank_pull_request_inbox(&[], &context), Err(Error::Validation { .. })));
}

#[test]
fn ranking_rejects_oversized_account_connection_id_with_empty_inbox() {
    let mut account = account_status();
    account.connection_id = "x".repeat(MAX_INBOX_ACCOUNT_STATUS_BYTES + 1);
    assert_oversized_status_rejected(account);
}

#[test]
fn ranking_rejects_oversized_provider_failure_with_empty_inbox() {
    let mut account = account_status();
    account.state = PrInboxAccountState::Failed {
        reason: PrInboxStaleReason::Provider(PrInboxProviderFailure {
            code: "failed".to_string(),
            status_code: None,
            message: "x".repeat(MAX_INBOX_ACCOUNT_STATUS_BYTES + 1),
        }),
    };
    assert_oversized_status_rejected(account);
}

#[test]
fn ranking_rejects_oversized_team_failure_with_empty_inbox() {
    let mut account = account_status();
    account.team_membership = Some(PrTeamMembershipStatus::RefreshFailed {
        detail: "x".repeat(MAX_INBOX_ACCOUNT_STATUS_BYTES + 1),
    });
    assert_oversized_status_rejected(account);
}

#[test]
fn ranking_rejects_combined_account_status_bytes_with_empty_inbox() {
    let mut context = context();
    let mut account = account_status();
    account.connection_id = "x".repeat(MAX_INBOX_ACCOUNT_STATUS_BYTES / 2);
    context.accounts = vec![account; 2];

    assert!(matches!(rank_pull_request_inbox(&[], &context), Err(Error::Validation { .. })));
}

#[test]
fn ranking_rejects_combined_row_bytes_before_ranking() {
    let mut rows = inputs(10);
    assert!(rows.len() >= 2);
    rows[0].row.pull_request.title = "x".repeat(MAX_INBOX_ROW_BYTES / 2 + 1);
    rows[1].row.pull_request.title = "x".repeat(MAX_INBOX_ROW_BYTES / 2 + 1);

    assert!(matches!(rank_pull_request_inbox(&rows, &context()), Err(Error::Validation { .. })));
}

#[test]
fn ranking_rejects_excessive_empty_label_count_before_cloning() {
    let mut rows = inputs(10);
    rows[0].row.pull_request.labels = Some(vec![String::new(); MAX_INBOX_LABELS_PER_ROW + 1]);

    assert!(matches!(rank_pull_request_inbox(&rows, &context()), Err(Error::Validation { .. })));
}

#[test]
fn ranking_rejects_excessive_estimated_label_allocation() {
    let mut rows = inputs(10);
    let population = rows.len();
    assert!(population >= 2);
    let label_bytes =
        MAX_INBOX_LABEL_ALLOCATION_BYTES / (population * MAX_INBOX_LABELS_PER_ROW) + 1;
    for row in &mut rows {
        row.row.pull_request.labels = Some(vec!["x".repeat(label_bytes); MAX_INBOX_LABELS_PER_ROW]);
    }
    let total_label_bytes = population * MAX_INBOX_LABELS_PER_ROW * label_bytes;
    assert!(total_label_bytes > MAX_INBOX_LABEL_ALLOCATION_BYTES);
    assert!(total_label_bytes < MAX_INBOX_ROW_BYTES);

    assert!(matches!(rank_pull_request_inbox(&rows, &context()), Err(Error::Validation { .. })));
}

fn assert_oversized_status_rejected(account: PrInboxAccountStatus) {
    let mut context = context();
    context.accounts.push(account);
    assert!(matches!(rank_pull_request_inbox(&[], &context), Err(Error::Validation { .. })));
}

#[test]
fn ranking_preserves_bounded_account_statuses_with_empty_inbox() {
    let mut context = context();
    context.accounts = vec![account_status(); MAX_INBOX_ACCOUNT_STATUSES];

    let ranking = rank_pull_request_inbox(&[], &context).expect("bounded account statuses");
    assert!(!ranking.accounts.is_empty());
    assert_eq!(ranking.accounts, context.accounts);
}

#[test]
fn ranking_breakdown_has_all_signals_and_checked_arithmetic() {
    let ranking = rank_pull_request_inbox(&inputs(10), &context()).expect("rank inbox");
    assert!(ranking.rows.len() >= 3);
    for ranked in &ranking.rows {
        assert_eq!(ranked.score_breakdown.len(), 7);
        let available = ranked
            .score_breakdown
            .iter()
            .filter(|component| matches!(component.value, InboxSignalValue::Available { .. }))
            .count();
        assert!(available >= 1);
        let score =
            ranked.score_breakdown.iter().map(|component| component.contribution).sum::<i64>();
        assert_eq!(score, ranked.rank_score);
    }
    let unavailable = ranking
        .rows
        .iter()
        .find(|ranked| ranked.row.pull_request.remote_pull_request_id == "1")
        .expect("unknown-signal row exists");
    let unavailable_components = unavailable
        .score_breakdown
        .iter()
        .filter(|component| matches!(component.value, InboxSignalValue::Unavailable))
        .collect::<Vec<_>>();
    assert!(!unavailable_components.is_empty());
    assert!(unavailable_components.iter().all(|component| component.contribution == 0));
}

#[test]
fn future_provider_update_has_zero_age_score() {
    let inputs = vec![InboxRankingInput {
        row: row(
            "future",
            "account",
            Some(EVALUATED_AT + FUTURE_AGE_DAYS * SECONDS_PER_DAY),
            10,
            false,
        ),
        review_requested_from_me: None,
        mentioned_me: None,
        ci_urgency: None,
        additions: None,
        deletions: None,
        configured_teammate_author: None,
    }];

    let ranking = rank_pull_request_inbox(&inputs, &context()).expect("rank future update");
    assert!(!ranking.rows.is_empty());
    let age = ranking.rows[0]
        .score_breakdown
        .iter()
        .find(|component| component.signal == InboxRankingSignal::AgeDays)
        .expect("age score exists");
    assert_eq!(age.value, InboxSignalValue::Available { raw_value: 0 });
}

#[test]
fn ranking_is_stable_across_input_order_and_fetch_time() {
    let first = rank_pull_request_inbox(&inputs(10), &context()).expect("first ranking");
    let mut shuffled = inputs(999);
    shuffled.reverse();
    let second = rank_pull_request_inbox(&shuffled, &context()).expect("second ranking");
    assert!(first.rows.len() >= 3);
    let first_ids = first
        .rows
        .iter()
        .map(|ranked| ranked.row.pull_request.remote_pull_request_id.as_str())
        .collect::<Vec<_>>();
    let second_ids = second
        .rows
        .iter()
        .map(|ranked| ranked.row.pull_request.remote_pull_request_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(first_ids, second_ids);
    let first_breakdowns =
        first.rows.iter().map(|ranked| &ranked.score_breakdown).collect::<Vec<_>>();
    let second_breakdowns =
        second.rows.iter().map(|ranked| &ranked.score_breakdown).collect::<Vec<_>>();
    assert_eq!(first_breakdowns, second_breakdowns);
}
