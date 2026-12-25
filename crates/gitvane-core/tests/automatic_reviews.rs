use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::automatic_reviews::AutomaticReviews;
use gitvane_core::notifications::{PullRequestFact, PullRequestScan};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::review_checkout::forget_review_branches;
use providers::transport::SpendCaller;
use shared_types::agent_runtime::AgentRunId;
use shared_types::automatic_review::{
    AutomaticReviewSettings, AutomaticReviewState, ReviewPass, ReviewSkip, ReviewTrigger,
    StoredAutomaticReview,
};
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::provider::ProviderKind;
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::{
    CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, RecordId, RepositoryRecord, ReviewBudget, ReviewRepository,
    StoredDeployment, StoredProviderKind, open_app_sql_store, start_automatic_review,
};
use tempfile::TempDir;
use workspace_runtime::automatic_review::{set_default_review_settings, stored_review};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::repository_scope::repository_identity_from_directory;

const CREDENTIAL: &str =
    "keychain:owner-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REMOTE_REPOSITORY: &str = "42";
const PULL_REQUEST: &str = "7001";
const FIRST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Fixture {
    directory: TempDir,
    environment: ProviderEnvironment,
    account: String,
}

async fn fixture(enabled: bool) -> Fixture {
    let directory = TempDir::new().unwrap();
    let store = Arc::new(open_app_sql_store(&directory.path().join("state")).unwrap());
    let checkout = directory.path().join("clone");
    git2::Repository::init(&checkout).unwrap();
    let git_dir = git_engine::repository_identity(checkout.to_str().unwrap()).unwrap();
    let account_id = RecordId::generate().unwrap();
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").unwrap(),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "1001".to_owned(),
            credential_reference: CredentialReference::parse(CREDENTIAL).unwrap(),
            login: None,
        })
        .await
        .unwrap();
    store
        .persist_repository_provider_link(
            RepositoryRecord {
                id: RecordId::generate().unwrap(),
                canonical_git_dir: LocalDirectoryPath::parse(git_dir.to_str().unwrap()).unwrap(),
                display_name: "clone".to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            },
            ProviderRepositoryRecord {
                id: RecordId::generate().unwrap(),
                provider_account_id: account_id.clone(),
                remote_repository_id: REMOTE_REPOSITORY.to_owned(),
                display_name: "clone".to_owned(),
                full_path: "owner/clone".to_owned(),
            },
            1,
        )
        .await
        .unwrap();
    let settings = AutomaticReviewSettings {
        prepare_requested: enabled,
        check_own: enabled,
        ..AutomaticReviewSettings::off()
    };
    set_default_review_settings(&store, &settings).unwrap();
    let environment = ProviderEnvironment::from_store(store, SpendCaller::Cli).unwrap();
    Fixture { directory, environment, account: account_id.as_str().to_owned() }
}

fn fact(account: &str, head: &str, requested: bool) -> PullRequestFact {
    PullRequestFact {
        identity: ProviderPrIdentity {
            provider_account_id: account.to_owned(),
            repository_remote_id: REMOTE_REPOSITORY.to_owned(),
            remote_pull_request_id: PULL_REQUEST.to_owned(),
        },
        provider_kind: ProviderKind::GitHub,
        repository: "owner/clone".to_owned(),
        number: 12,
        title: "Change".to_owned(),
        authored: !requested,
        review_requested: requested,
        checks: None,
        head_oid: head.to_owned(),
        head_branch: None,
        review: None,
    }
}

fn numbered(account: &str, number: u64) -> PullRequestFact {
    let mut fact = fact(account, FIRST_HEAD, true);
    fact.identity.remote_pull_request_id = number.to_string();
    fact.number = number;
    fact
}

fn record(
    fixture: &Fixture,
    pull_request: &ProviderPrIdentity,
    state: AutomaticReviewState,
    day: &str,
) -> PathBuf {
    let common = fixture.directory.path().join("clone").join(".git");
    let identity = repository_identity_from_directory(&common).unwrap();
    let candidate = StoredAutomaticReview {
        directory_identity: identity.as_str().to_owned(),
        pull_request: pull_request.clone(),
        number: 12,
        trigger: ReviewTrigger::ReviewRequested,
        base_oid: SECOND_HEAD.to_owned(),
        head_oid: FIRST_HEAD.to_owned(),
        reviewed_head: Some(FIRST_HEAD.to_owned()),
        state,
        findings: Vec::new(),
        without_diff: Vec::new(),
        updated_at_ms: 0,
    };
    let repository = ReviewRepository { directory: common.to_str().unwrap(), identity: &identity };
    let budget = ReviewBudget { day, daily_limit: 1 };
    start_automatic_review(fixture.environment.store(), repository, budget, &candidate).unwrap();
    common
}

fn scan(facts: Vec<PullRequestFact>) -> PullRequestScan {
    PullRequestScan { facts, ..PullRequestScan::default() }
}

#[tokio::test]
async fn two_heads_within_a_minute_give_one_due_review_for_the_second() {
    let fixture = fixture(true).await;
    let mut reviews = AutomaticReviews::new(fixture.directory.path());
    let first = scan(vec![fact(&fixture.account, FIRST_HEAD, true)]);
    let second = scan(vec![fact(&fixture.account, SECOND_HEAD, true)]);
    let environment = &fixture.environment;
    assert!(reviews.due(environment, &first, 0).await.unwrap().is_empty());
    assert!(reviews.due(environment, &second, 30_000).await.unwrap().is_empty());
    assert!(reviews.due(environment, &second, 70_000).await.unwrap().is_empty());
    let due = reviews.due(environment, &second, 90_000).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].head_oid, SECOND_HEAD);
    assert!(reviews.due(environment, &second, 100_000).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_pull_request_in_both_buckets_is_due_once_as_a_requested_review() {
    let fixture = fixture(true).await;
    let mut reviews = AutomaticReviews::new(fixture.directory.path());
    let both = scan(vec![
        fact(&fixture.account, FIRST_HEAD, false),
        fact(&fixture.account, FIRST_HEAD, true),
    ]);
    assert!(reviews.due(&fixture.environment, &both, 0).await.unwrap().is_empty());
    let due = reviews.due(&fixture.environment, &both, 60_000).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(due[0].review_requested);
}

#[tokio::test]
async fn only_the_lock_holder_with_the_review_switched_on_gets_work() {
    let on = fixture(true).await;
    let listed = scan(vec![fact(&on.account, FIRST_HEAD, true)]);
    let mut holder = AutomaticReviews::new(on.directory.path());
    let mut other = AutomaticReviews::new(on.directory.path());
    holder.due(&on.environment, &listed, 0).await.unwrap();
    other.due(&on.environment, &listed, 0).await.unwrap();
    assert!(other.due(&on.environment, &listed, 60_000).await.unwrap().is_empty());
    assert_eq!(holder.due(&on.environment, &listed, 60_000).await.unwrap().len(), 1);

    let off = fixture(false).await;
    let listed = scan(vec![fact(&off.account, FIRST_HEAD, true)]);
    let mut reviews = AutomaticReviews::new(off.directory.path());
    reviews.due(&off.environment, &listed, 0).await.unwrap();
    assert!(reviews.due(&off.environment, &listed, 60_000).await.unwrap().is_empty());
}

#[tokio::test]
async fn an_old_review_of_an_unlisted_pull_request_is_forgotten_after_a_complete_listing() {
    let fixture = fixture(true).await;
    let pull_request = fact(&fixture.account, FIRST_HEAD, true).identity;
    let common = record(&fixture, &pull_request, AutomaticReviewState::Ready, "monday");
    let store = fixture.environment.store();
    let mut listing = scan(Vec::new());
    listing.synced_accounts.insert(fixture.account.clone());
    listing.truncated = true;
    let mut reviews = AutomaticReviews::new(fixture.directory.path());
    let long_after = 40 * 24 * 60 * 60 * 1000;
    reviews.due(&fixture.environment, &listing, long_after).await.unwrap();
    assert!(stored_review(store, &common, &pull_request).unwrap().is_some());
    listing.truncated = false;
    reviews.due(&fixture.environment, &listing, long_after).await.unwrap();
    assert!(stored_review(store, &common, &pull_request).unwrap().is_none());
}

#[tokio::test]
async fn what_is_decided_at_a_head_is_not_offered_again() {
    const NOON_MS: i64 = 1_766_664_000_000;
    const TWO_DAYS_MS: i64 = 2 * 24 * 60 * 60 * 1000;
    let fixture = fixture(true).await;
    let settings = AutomaticReviewSettings {
        prepare_requested: true,
        daily_limit: 1,
        ..AutomaticReviewSettings::off()
    };
    set_default_review_settings(fixture.environment.store(), &settings).unwrap();
    let facts: Vec<_> = (1..=3).map(|number| numbered(&fixture.account, number)).collect();
    let today = jiff::Timestamp::from_millisecond(NOON_MS)
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::system())
        .date()
        .to_string();
    let running = AutomaticReviewState::Running {
        pass: ReviewPass::Find,
        run_id: AgentRunId::generate().unwrap(),
        candidates: Vec::new(),
    };
    record(&fixture, &facts[0].identity, running, &today);
    let too_large = AutomaticReviewState::Skipped(ReviewSkip::ChangeTooLarge);
    record(&fixture, &facts[1].identity, too_large, &today);
    let limited = AutomaticReviewState::Skipped(ReviewSkip::DailyLimitReached);
    record(&fixture, &facts[2].identity, limited, &today);
    let listed = scan(facts[1..].to_vec());

    let mut reviews = AutomaticReviews::new(fixture.directory.path());
    reviews.due(&fixture.environment, &listed, NOON_MS - 60_000).await.unwrap();
    assert!(reviews.due(&fixture.environment, &listed, NOON_MS).await.unwrap().is_empty());
    let later = NOON_MS + TWO_DAYS_MS;
    let due = reviews.due(&fixture.environment, &listed, later).await.unwrap();
    assert_eq!(due.iter().map(|fact| fact.number).collect::<Vec<_>>(), [3]);
}

#[tokio::test]
async fn a_low_number_that_is_offered_again_does_not_hold_back_the_others() {
    const RETRY_MS: i64 = 10 * 60 * 1000;
    let fixture = fixture(true).await;
    let facts: Vec<_> = (1..=3).map(|number| numbered(&fixture.account, number)).collect();
    let listed = scan(facts.clone());
    let mut reviews = AutomaticReviews::new(fixture.directory.path());
    reviews.due(&fixture.environment, &listed, 0).await.unwrap();
    let mut offered = Vec::new();
    for round in 1..=facts.len() {
        let now = i64::try_from(round).unwrap() * RETRY_MS;
        let due = reviews.due(&fixture.environment, &listed, now).await.unwrap();
        assert_eq!(due.len(), 1);
        offered.push(due[0].number);
        assert!(reviews.due(&fixture.environment, &listed, now).await.unwrap().is_empty());
        reviews.ended(&due[0].identity);
    }
    assert_eq!(offered, [1, 2, 3]);
}

#[tokio::test(flavor = "multi_thread")]
async fn private_branches_stay_while_their_review_runs() {
    let fixture = fixture(true).await;
    let path = fixture.directory.path().join("clone").canonicalize().unwrap();
    let repository = git2::Repository::open(&path).unwrap();
    let signature = test_support::signature("fixture", "fixture@example.invalid");
    let tip = test_support::commit_blob_tree(&repository, None, &[], &[], "tip", &signature);
    let branch = |number: u64| git_engine::review_branch_ref("origin", &format!("{number}-source"));
    for number in [12, 13] {
        repository.reference(&branch(number), tip, false, "fixture").unwrap();
    }
    let session = DashboardSession::open(
        Arc::clone(fixture.environment.store()),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .unwrap();
    session.open_repository(path.clone()).await.unwrap();
    let pull_request = fact(&fixture.account, FIRST_HEAD, true).identity;
    let running = AutomaticReviewState::Running {
        pass: ReviewPass::Find,
        run_id: AgentRunId::generate().unwrap(),
        candidates: Vec::new(),
    };
    let common = record(&fixture, &pull_request, running, "2026-12-25");
    let held = || git_engine::review_branches(path.to_str().unwrap()).unwrap();

    forget_review_branches(&session, &path, &common, Some(12)).await.unwrap();
    assert_eq!(held().len(), 2);
    forget_review_branches(&session, &path, &common, None).await.unwrap();
    assert_eq!(held(), [(branch(12), tip.to_string())]);
    set_ready(&fixture, &common, &pull_request);
    forget_review_branches(&session, &path, &common, Some(12)).await.unwrap();
    assert!(held().is_empty());
}

fn set_ready(fixture: &Fixture, common: &Path, pull_request: &ProviderPrIdentity) {
    let identity = repository_identity_from_directory(common).unwrap();
    let repository = ReviewRepository { directory: common.to_str().unwrap(), identity: &identity };
    let store = fixture.environment.store();
    let changed = store::update_automatic_review(store, repository, pull_request, |mut review| {
        review.state = AutomaticReviewState::Ready;
        Some(review)
    })
    .unwrap();
    assert!(changed.is_some());
}
