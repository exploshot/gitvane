use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_views_impl, preview_saved_pr_view_matches_impl,
    reorder_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use ngg::error::IpcErrorCode;
use providers::contract::time::Clock;
use shared_errors::{Error, SavedPrViewRejection};
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::saved_pr_view_ipc::{
    SavedPrViewInput, SavedPrViewOrigin, SavedPrViewPage, SavedPrViewRejectionReason,
    SAVED_PR_VIEW_LIST_LIMIT, SAVED_PR_VIEW_MATCH_LIMIT,
};
use store::{
    open_app_sql_store, CredentialReference, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, RecordId, SavedPrViewRecord, SqlStore, StoredDeployment,
    StoredProviderKind,
};
use tempfile::TempDir;

const BASE_TIMESTAMP: i64 = 1_700_000_000;
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CREDENTIAL_A: &str =
    "keychain:owner-v1-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const CREDENTIAL_B: &str =
    "keychain:owner-v1-fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const ACCOUNT_A_REMOTE: &str = "12345";
const ACCOUNT_B_REMOTE: &str = "67890";
const ACCOUNT_LOGIN: &str = "octocat";
const ACCOUNT_A_TITLE: &str = "account a change";
const ACCOUNT_B_TITLE: &str = "account b change";
const OVERFLOW_VIEW_NAME: &str = "written past the scoped bound";
// see NGG-339: review-requested is the only default preset the schema can translate.
const SUPPORTED_PRESET_COUNT: usize = 1;
const UNSUPPORTED_PRESET_COUNT: usize = store::DEFAULT_PRESET_COUNT - SUPPORTED_PRESET_COUNT;

struct TestClock(AtomicI64);

impl TestClock {
    fn new(start: i64) -> Self {
        Self(AtomicI64::new(start))
    }
}

impl Clock for TestClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        Ok(self.0.fetch_add(1, Ordering::SeqCst))
    }
}

struct Fixture {
    _dir: TempDir,
    store: Arc<SqlStore>,
    account_a: String,
    account_b: String,
    repository_a: RecordId,
    repository_b: RecordId,
}

async fn register_account(
    store: &SqlStore,
    remote_account_id: &str,
    credential: &str,
    display_name: &str,
) -> (RecordId, RecordId) {
    let account_id = RecordId::generate().unwrap();
    let repository_id = RecordId::generate().unwrap();

    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
            remote_account_id: remote_account_id.to_owned(),
            credential_reference: CredentialReference::parse(credential).unwrap(),
            login: Some(ACCOUNT_LOGIN.to_string()),
        })
        .await
        .unwrap();

    store
        .upsert_provider_repository(ProviderRepositoryRecord {
            id: repository_id.clone(),
            provider_account_id: account_id.clone(),
            remote_repository_id: remote_account_id.to_owned(),
            display_name: display_name.to_owned(),
            full_path: display_name.to_owned(),
        })
        .await
        .unwrap();

    (account_id, repository_id)
}

async fn insert_pull_request(store: &SqlStore, repository_id: &RecordId, number: i32, title: &str) {
    store
        .upsert_pull_request(PullRequestRecord {
            id: RecordId::generate().unwrap(),
            provider_repository_id: repository_id.clone(),
            remote_pull_request_id: format!("{}-{number}", repository_id.as_str()),
            number,
            title: title.to_owned(),
            state: PullRequestState::Open,
            head_oid: store::CommitOid::parse(HEAD_OID).unwrap(),
            fetched_at: BASE_TIMESTAMP,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
        })
        .await
        .unwrap();
}

async fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let store = Arc::new(open_app_sql_store(&dir.path().join("app_data")).unwrap());

    let (account_a, repository_a) =
        register_account(&store, ACCOUNT_A_REMOTE, CREDENTIAL_A, "octocat/alpha").await;
    let (account_b, repository_b) =
        register_account(&store, ACCOUNT_B_REMOTE, CREDENTIAL_B, "octocat/beta").await;

    Fixture {
        _dir: dir,
        store,
        account_a: account_a.as_str().to_owned(),
        account_b: account_b.as_str().to_owned(),
        repository_a,
        repository_b,
    }
}

fn supported_input(name: &str, sort_order: i32) -> SavedPrViewInput {
    SavedPrViewInput {
        id: None,
        name: name.to_owned(),
        filter: PrQuery::State(PrQueryState::Open),
        sort_order,
    }
}

fn expect_saved_view_rejection(error: Error) -> SavedPrViewRejection {
    match error {
        Error::SavedPrView { reason } => reason,
        other => panic!("expected a saved view refusal, got {other:?}"),
    }
}

fn owned_order(page: &SavedPrViewPage) -> Vec<String> {
    let mut rows: Vec<(i32, String)> = page
        .views
        .iter()
        .map(|view| (view.sort_order, view.id.clone()))
        .chain(page.rejected.iter().map(|entry| (entry.sort_order, entry.id.clone())))
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    rows.into_iter().map(|(_, id)| id).collect()
}

#[tokio::test]
async fn a_first_listing_for_an_account_seeds_the_default_presets() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let page =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();

    let seeded = page.views.len() + page.rejected.len();
    assert_eq!(
        seeded,
        store::DEFAULT_PRESET_COUNT,
        "the first listing must seed exactly the default preset set"
    );
    assert_eq!(page.views.len(), SUPPORTED_PRESET_COUNT);
    assert_eq!(
        page.rejected.len(),
        UNSUPPORTED_PRESET_COUNT,
        "every seeded preset but review-requested names a predicate without a column"
    );
    for rejection in &page.rejected {
        assert_eq!(rejection.origin, SavedPrViewOrigin::Preset, "{}", rejection.name);
        match &rejection.reason {
            SavedPrViewRejectionReason::UnsupportedPredicate { predicate } => {
                assert!(!predicate.is_empty(), "{}", rejection.name);
            }
            other => panic!("a seeded preset reported {other:?}"),
        }
    }
    assert_eq!(page.limit, SAVED_PR_VIEW_LIST_LIMIT);
    assert!(!page.truncated);
    assert_eq!(owned_order(&page).len(), store::DEFAULT_PRESET_COUNT);
}

#[tokio::test]
async fn an_edited_preset_survives_a_later_listing() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let first =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(first.rejected.len(), UNSUPPORTED_PRESET_COUNT);

    let preset_id = first.rejected[0].id.clone();
    let edited = SavedPrViewInput {
        id: Some(preset_id.clone()),
        name: "renamed preset".to_owned(),
        filter: PrQuery::State(PrQueryState::Open),
        sort_order: 0,
    };
    upsert_saved_pr_view_impl(&fixture.store, fixture.account_a.clone(), edited, &clock)
        .await
        .unwrap();

    let second =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    let surviving: Vec<_> = second.views.iter().filter(|view| view.id == preset_id).collect();
    assert_eq!(surviving.len(), 1, "the edited preset must survive a re-listing");
    assert_eq!(surviving[0].name, "renamed preset");
    assert_eq!(surviving[0].origin, SavedPrViewOrigin::Preset);
    assert_eq!(second.views.len() + second.rejected.len(), store::DEFAULT_PRESET_COUNT);
}

#[tokio::test]
async fn deleting_every_view_does_not_resurrect_the_default_presets() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let seeded =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    let owned = owned_order(&seeded);
    assert_eq!(owned.len(), store::DEFAULT_PRESET_COUNT);

    for id in &owned {
        delete_saved_pr_view_impl(&fixture.store, fixture.account_a.clone(), id.clone())
            .await
            .unwrap();
    }

    let after =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(
        after.views.len() + after.rejected.len(),
        0,
        "a deleted preset set must not be seeded again"
    );
}

#[tokio::test]
async fn a_reopened_store_does_not_reseed_the_default_presets() {
    let dir = TempDir::new().unwrap();
    let app_data_dir = dir.path().join("app_data");
    let clock = TestClock::new(BASE_TIMESTAMP);

    let account = {
        let store = Arc::new(open_app_sql_store(&app_data_dir).unwrap());
        let (account_id, _repository_id) =
            register_account(&store, ACCOUNT_A_REMOTE, CREDENTIAL_A, "octocat/alpha").await;
        let account = account_id.as_str().to_owned();

        let seeded = list_saved_pr_views_impl(&store, account.clone(), &clock).await.unwrap();
        let owned = owned_order(&seeded);
        assert_eq!(owned.len(), store::DEFAULT_PRESET_COUNT);
        for id in &owned {
            delete_saved_pr_view_impl(&store, account.clone(), id.clone()).await.unwrap();
        }
        store.close().await.unwrap();
        assert!(
            list_saved_pr_views_impl(&store, account.clone(), &clock).await.is_err(),
            "a closed store must refuse further work instead of holding the database file"
        );
        account
    };

    let reopened = Arc::new(open_app_sql_store(&app_data_dir).unwrap());
    let page = list_saved_pr_views_impl(&reopened, account, &clock).await.unwrap();
    assert_eq!(page.views.len() + page.rejected.len(), 0, "the seeding fact must survive a reopen");
}

#[tokio::test]
async fn an_upserted_view_is_listed_for_its_own_account_and_hidden_from_another() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let created = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("open work", 0),
        &clock,
    )
    .await
    .unwrap();
    assert_eq!(created.provider_account_id, fixture.account_a);
    assert_eq!(created.origin, SavedPrViewOrigin::Custom);

    let owner_page =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    let owned: Vec<_> = owner_page.views.iter().filter(|view| view.id == created.id).collect();
    assert_eq!(owned.len(), 1);

    let other_page =
        list_saved_pr_views_impl(&fixture.store, fixture.account_b.clone(), &clock).await.unwrap();
    assert!(
        other_page.views.len() + other_page.rejected.len() >= store::DEFAULT_PRESET_COUNT,
        "the other account listing must be populated before asserting an absence"
    );
    assert!(
        other_page.views.iter().all(|view| view.id != created.id),
        "a view saved under one account leaked into another"
    );
    assert!(other_page.rejected.iter().all(|entry| entry.id != created.id));
}

#[tokio::test]
async fn deleting_a_view_removes_it_from_the_owning_account_listing() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let created = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("throwaway", 0),
        &clock,
    )
    .await
    .unwrap();

    let before =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(before.views.iter().filter(|view| view.id == created.id).count(), 1);

    delete_saved_pr_view_impl(&fixture.store, fixture.account_a.clone(), created.id.clone())
        .await
        .unwrap();

    let after =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert!(
        after.views.len() + after.rejected.len() > 0,
        "the listing must stay populated so the absence below is meaningful"
    );
    assert_eq!(after.views.iter().filter(|view| view.id == created.id).count(), 0);
}

#[tokio::test]
async fn deleting_a_view_from_another_account_is_a_typed_refusal() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let created = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("account a only", 0),
        &clock,
    )
    .await
    .unwrap();

    let error =
        delete_saved_pr_view_impl(&fixture.store, fixture.account_b.clone(), created.id.clone())
            .await
            .expect_err("a cross-account delete must not silently succeed");
    assert!(matches!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::NotOwnedByAccount { .. }
    ));

    let still_there =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(still_there.views.iter().filter(|view| view.id == created.id).count(), 1);
}

#[tokio::test]
async fn a_reorder_naming_a_view_owned_by_another_account_is_refused_as_not_owned() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let foreign = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("account a ordering", 0),
        &clock,
    )
    .await
    .unwrap();

    let listed =
        list_saved_pr_views_impl(&fixture.store, fixture.account_b.clone(), &clock).await.unwrap();
    let owned = owned_order(&listed);
    assert_eq!(owned.len(), store::DEFAULT_PRESET_COUNT);
    assert!(!owned.contains(&foreign.id));

    let mut requested = owned.clone();
    requested.pop();
    requested.push(foreign.id.clone());
    assert_eq!(
        requested.len(),
        owned.len(),
        "the cardinality must match so only the ownership check can refuse"
    );

    let error =
        reorder_saved_pr_views_impl(&fixture.store, fixture.account_b.clone(), requested, &clock)
            .await
            .expect_err("a cross-account reorder must not silently succeed");
    assert_eq!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::NotOwnedByAccount { view_id: foreign.id.clone() }
    );

    let after =
        list_saved_pr_views_impl(&fixture.store, fixture.account_b.clone(), &clock).await.unwrap();
    assert_eq!(owned_order(&after), owned, "a refused reorder must leave the order untouched");
}

#[tokio::test]
async fn a_reorder_that_omits_an_owned_view_is_refused_as_order_incomplete() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let seeded =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(owned_order(&seeded).len(), store::DEFAULT_PRESET_COUNT);

    let mut ids = Vec::new();
    for (index, name) in ["first", "second", "third"].into_iter().enumerate() {
        let created = upsert_saved_pr_view_impl(
            &fixture.store,
            fixture.account_a.clone(),
            supported_input(name, index as i32),
            &clock,
        )
        .await
        .unwrap();
        ids.push(created.id);
    }
    assert_eq!(ids.len(), 3);

    let expected_owned = store::DEFAULT_PRESET_COUNT + ids.len();
    let listed =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(owned_order(&listed).len(), expected_owned);

    let requested = ids[..2].to_vec();
    let error = reorder_saved_pr_views_impl(
        &fixture.store,
        fixture.account_a.clone(),
        requested.clone(),
        &clock,
    )
    .await
    .expect_err("a partial order must be refused");
    assert_eq!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::OrderIncomplete { requested: requested.len(), owned: expected_owned }
    );
}

#[tokio::test]
async fn a_reorder_naming_the_same_view_twice_is_refused() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let created = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("only one", 0),
        &clock,
    )
    .await
    .unwrap();

    let error = reorder_saved_pr_views_impl(
        &fixture.store,
        fixture.account_a.clone(),
        vec![created.id.clone(), created.id],
        &clock,
    )
    .await
    .expect_err("a duplicated id must be refused");
    assert!(matches!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::DuplicateInOrder { .. }
    ));
}

#[tokio::test]
async fn a_listing_then_a_reorder_of_every_owned_view_succeeds() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let seeded =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(seeded.views.len(), SUPPORTED_PRESET_COUNT);
    assert_eq!(seeded.rejected.len(), UNSUPPORTED_PRESET_COUNT);

    let custom = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("my open work", 0),
        &clock,
    )
    .await
    .unwrap();

    let listed =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    let mut order = owned_order(&listed);
    assert_eq!(order.len(), store::DEFAULT_PRESET_COUNT + 1);
    assert!(order.contains(&custom.id));

    order.reverse();
    reorder_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), order.clone(), &clock)
        .await
        .expect("a reorder naming every listed view must be accepted");

    let after =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(owned_order(&after), order);
}

#[tokio::test]
async fn a_reorder_survives_a_reopen_of_the_store() {
    let dir = TempDir::new().unwrap();
    let app_data_dir = dir.path().join("app_data");
    let clock = TestClock::new(BASE_TIMESTAMP);

    let prepared = {
        let store = Arc::new(open_app_sql_store(&app_data_dir).unwrap());
        let (account_id, _repository_id) =
            register_account(&store, ACCOUNT_A_REMOTE, CREDENTIAL_A, "octocat/alpha").await;
        let account = account_id.as_str().to_owned();

        let seeded = list_saved_pr_views_impl(&store, account.clone(), &clock).await.unwrap();
        assert_eq!(owned_order(&seeded).len(), store::DEFAULT_PRESET_COUNT);

        for (index, name) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
            upsert_saved_pr_view_impl(
                &store,
                account.clone(),
                supported_input(name, index as i32),
                &clock,
            )
            .await
            .unwrap();
        }

        let listed = list_saved_pr_views_impl(&store, account.clone(), &clock).await.unwrap();
        let mut reversed = owned_order(&listed);
        assert_eq!(reversed.len(), store::DEFAULT_PRESET_COUNT + 3);
        reversed.reverse();

        reorder_saved_pr_views_impl(&store, account.clone(), reversed.clone(), &clock)
            .await
            .unwrap();

        let before = list_saved_pr_views_impl(&store, account.clone(), &clock).await.unwrap();
        assert_eq!(owned_order(&before), reversed);

        store.close().await.unwrap();
        assert!(
            list_saved_pr_views_impl(&store, account.clone(), &clock).await.is_err(),
            "a closed store must refuse further work instead of holding the database file"
        );

        (account, reversed)
    };

    let (account, expected) = prepared;
    let reopened = Arc::new(open_app_sql_store(&app_data_dir).unwrap());
    let page = list_saved_pr_views_impl(&reopened, account, &clock).await.unwrap();
    let ordered = owned_order(&page);
    assert_eq!(ordered.len(), expected.len());
    assert!(!ordered.is_empty(), "a reopened listing with no rows cannot prove an order");
    assert_eq!(ordered, expected);
}

#[tokio::test]
async fn an_order_longer_than_the_page_bound_is_refused_before_any_id_is_parsed() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).unwrap();
    let oversized: Vec<String> = (0..=limit).map(|index| format!("not an id {index}")).collect();
    assert!(oversized.len() > limit);

    let error = reorder_saved_pr_views_impl(
        &fixture.store,
        fixture.account_a.clone(),
        oversized.clone(),
        &clock,
    )
    .await
    .expect_err("an order past the page bound must be refused");
    assert_eq!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::OrderTooLarge { requested: oversized.len(), limit }
    );
}

#[tokio::test]
async fn an_account_cannot_own_more_views_than_a_listing_can_name() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).unwrap();
    let seeded =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    let already = owned_order(&seeded).len();
    assert_eq!(already, store::DEFAULT_PRESET_COUNT);

    for index in already..limit {
        upsert_saved_pr_view_impl(
            &fixture.store,
            fixture.account_a.clone(),
            supported_input(&format!("bulk view {index}"), index as i32),
            &clock,
        )
        .await
        .unwrap();
    }

    let full =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(owned_order(&full).len(), limit);
    assert!(!full.truncated);

    let error = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("one view too many", 0),
        &clock,
    )
    .await
    .expect_err("an account at its bound must refuse another view");
    assert_eq!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::AccountLimitReached { limit }
    );

    fixture
        .store
        .upsert_saved_pr_view(SavedPrViewRecord {
            id: RecordId::generate().unwrap(),
            provider_account_id: Some(RecordId::parse(&fixture.account_a).unwrap()),
            name: OVERFLOW_VIEW_NAME.to_owned(),
            filter: PrQuery::State(PrQueryState::Open),
            sort_order: i32::MAX,
            updated_at: BASE_TIMESTAMP,
        })
        .await
        .unwrap();

    let overflowed =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert_eq!(owned_order(&overflowed).len(), limit);
    assert!(overflowed.truncated, "a listing that cannot name every owned row must say so");
}

#[tokio::test]
async fn seeding_at_the_account_bound_never_exceeds_the_listing_limit() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).unwrap();
    for index in 0..limit {
        upsert_saved_pr_view_impl(
            &fixture.store,
            fixture.account_a.clone(),
            supported_input(&format!("bulk view {index}"), index as i32),
            &clock,
        )
        .await
        .unwrap();
    }

    let listed =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    assert!(!listed.truncated, "seeding pushed the account past the listing limit");
    let order = owned_order(&listed);
    assert_eq!(order.len(), limit);

    reorder_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), order, &clock)
        .await
        .expect("a reorder naming the listed ids must succeed");
}

#[tokio::test]
async fn an_unsupported_predicate_is_refused_rather_than_counted_as_zero() {
    let fixture = fixture().await;
    insert_pull_request(&fixture.store, &fixture.repository_a, 1, ACCOUNT_A_TITLE).await;

    let error = preview_saved_pr_view_matches_impl(
        &fixture.store,
        fixture.account_a.clone(),
        PrQuery::CiStatus(store::PRESET_FAILING_CI_VALUE.to_owned()),
    )
    .await
    .expect_err("an unsupported predicate must not return an empty result");
    let ipc = ngg::error::IpcError::from(&error);
    assert_eq!(ipc.code, IpcErrorCode::Validation);
    assert!(ipc.message.contains(store::UNSUPPORTED_PREDICATE_MESSAGE), "{}", ipc.message);
}

#[tokio::test]
async fn an_unsupported_predicate_is_refused_on_upsert() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let input = SavedPrViewInput {
        id: None,
        name: "conflicted only".to_owned(),
        filter: PrQuery::HasConflict(true),
        sort_order: 0,
    };
    let error = upsert_saved_pr_view_impl(&fixture.store, fixture.account_a.clone(), input, &clock)
        .await
        .expect_err("an unsupported predicate must not be persisted");
    assert!(error.to_string().contains(store::UNSUPPORTED_PREDICATE_MESSAGE), "{error}");
}

#[tokio::test]
async fn a_preview_counts_only_the_requesting_accounts_pull_requests() {
    let fixture = fixture().await;

    const ACCOUNT_A_PULL_REQUESTS: u32 = 3;
    const ACCOUNT_B_PULL_REQUESTS: u32 = 2;
    for number in 1..=ACCOUNT_A_PULL_REQUESTS {
        insert_pull_request(&fixture.store, &fixture.repository_a, number as i32, ACCOUNT_A_TITLE)
            .await;
    }
    for number in 1..=ACCOUNT_B_PULL_REQUESTS {
        insert_pull_request(&fixture.store, &fixture.repository_b, number as i32, ACCOUNT_B_TITLE)
            .await;
    }

    let unscoped = fixture
        .store
        .list_pull_requests_matching_filter(PrQuery::State(PrQueryState::Open))
        .await
        .unwrap();
    assert_eq!(
        unscoped.pull_requests.len() as u32,
        ACCOUNT_A_PULL_REQUESTS + ACCOUNT_B_PULL_REQUESTS,
        "the fixture population must span both accounts"
    );

    let preview = preview_saved_pr_view_matches_impl(
        &fixture.store,
        fixture.account_a.clone(),
        PrQuery::State(PrQueryState::Open),
    )
    .await
    .unwrap();
    assert_eq!(preview.matched, ACCOUNT_A_PULL_REQUESTS);
    assert!(!preview.truncated);
    assert_eq!(preview.limit, SAVED_PR_VIEW_MATCH_LIMIT);

    let other = preview_saved_pr_view_matches_impl(
        &fixture.store,
        fixture.account_b.clone(),
        PrQuery::State(PrQueryState::Open),
    )
    .await
    .unwrap();
    assert_eq!(other.matched, ACCOUNT_B_PULL_REQUESTS);
}

#[tokio::test]
async fn an_oversized_filter_is_rejected_before_the_query_runs() {
    let fixture = fixture().await;
    insert_pull_request(&fixture.store, &fixture.repository_a, 1, ACCOUNT_A_TITLE).await;

    let mut nested = PrQuery::State(PrQueryState::Open);
    for _ in 0..=shared_types::PR_QUERY_MAX_DEPTH {
        nested = PrQuery::Not(Box::new(nested));
    }

    let error =
        preview_saved_pr_view_matches_impl(&fixture.store, fixture.account_a.clone(), nested)
            .await
            .expect_err("a filter past the depth budget must be refused");
    assert_eq!(ngg::error::IpcError::from(&error).code, IpcErrorCode::Validation);

    let mut clauses = Vec::with_capacity(shared_types::PR_QUERY_MAX_CLAUSES + 1);
    for _ in 0..=shared_types::PR_QUERY_MAX_CLAUSES {
        clauses.push(PrQuery::State(PrQueryState::Open));
    }
    assert!(clauses.len() > shared_types::PR_QUERY_MAX_CLAUSES);
    let wide = PrQuery::And(clauses);

    let error = preview_saved_pr_view_matches_impl(&fixture.store, fixture.account_a.clone(), wide)
        .await
        .expect_err("a filter past the clause budget must be refused");
    assert_eq!(ngg::error::IpcError::from(&error).code, IpcErrorCode::Validation);
}

#[tokio::test]
async fn an_upsert_naming_a_view_owned_by_another_account_is_refused() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let created = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("belongs to a", 0),
        &clock,
    )
    .await
    .unwrap();

    let hijack = SavedPrViewInput {
        id: Some(created.id.clone()),
        name: "stolen".to_owned(),
        filter: PrQuery::State(PrQueryState::Open),
        sort_order: 0,
    };
    let error =
        upsert_saved_pr_view_impl(&fixture.store, fixture.account_b.clone(), hijack, &clock)
            .await
            .expect_err("a cross-account upsert must not re-parent the row");
    assert!(matches!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::NotOwnedByAccount { .. }
    ));

    let owner =
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone(), &clock).await.unwrap();
    let kept: Vec<_> = owner.views.iter().filter(|view| view.id == created.id).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "belongs to a");
}

#[tokio::test]
async fn an_unknown_provider_account_is_refused_rather_than_listed_empty() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let absent = RecordId::generate().unwrap().as_str().to_owned();

    let error = list_saved_pr_views_impl(&fixture.store, absent, &clock)
        .await
        .expect_err("an unknown account must not return an empty page");
    assert_eq!(ngg::error::IpcError::from(&error).code, IpcErrorCode::Validation);
}

#[test]
fn every_saved_view_refusal_reaches_the_wire_as_a_typed_discriminant() {
    let cases = [
        (
            SavedPrViewRejection::NotOwnedByAccount { view_id: "private-id".into() },
            "notOwnedByAccount",
        ),
        (
            SavedPrViewRejection::DuplicateInOrder { view_id: "private-id".into() },
            "duplicateInOrder",
        ),
        (SavedPrViewRejection::OrderIncomplete { requested: 2, owned: 3 }, "orderIncomplete"),
        (SavedPrViewRejection::OrderTooLarge { requested: 300, limit: 256 }, "orderTooLarge"),
        (SavedPrViewRejection::AccountLimitReached { limit: 256 }, "accountLimitReached"),
    ];

    let parsed = syn::parse_file(include_str!("../../crates/shared-errors/src/saved_pr_view.rs"))
        .expect("valid shared-errors source");
    let declared = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "SavedPrViewRejection" => {
                Some(item.variants.len())
            }
            _ => None,
        })
        .expect("SavedPrViewRejection is declared");
    assert!(declared > 0, "the refusal enum has no variants to cover");
    assert_eq!(cases.len(), declared, "every refusal variant needs a wire case");

    for (reason, wire_reason) in cases {
        let error = Error::SavedPrView { reason };
        let message = error.to_string();
        let ipc = ngg::error::IpcError::from(error);
        assert_eq!(ipc.code, IpcErrorCode::SavedPrView);
        assert_eq!(
            serde_json::to_value(ipc).unwrap(),
            serde_json::json!({
                "code": "saved_pr_view",
                "message": message,
                "refusal": { "kind": "savedPrView", "reason": wire_reason },
            })
        );
    }
}
