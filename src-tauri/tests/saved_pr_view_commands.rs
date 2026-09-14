use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use ngg::error::IpcErrorCode;
use ngg::saved_pr_view_commands::{
    delete_saved_pr_view_impl, list_saved_pr_views_impl, preview_saved_pr_view_matches_impl,
    reorder_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use providers::contract::time::Clock;
use shared_errors::{Error, SavedPrViewRejection};
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::saved_pr_view_ipc::{
    SavedPrViewInput, SavedPrViewOrigin, SAVED_PR_VIEW_LIST_LIMIT, SAVED_PR_VIEW_MATCH_LIMIT,
};
use store::{
    open_app_sql_store, CredentialReference, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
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
const ACCOUNT_A_TITLE: &str = "account a change";
const ACCOUNT_B_TITLE: &str = "account b change";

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
            host: "api.github.com".to_owned(),
            remote_account_id: remote_account_id.to_owned(),
            credential_reference: CredentialReference::parse(credential).unwrap(),
        })
        .await
        .unwrap();

    store
        .upsert_provider_repository(ProviderRepositoryRecord {
            id: repository_id.clone(),
            provider_account_id: account_id.clone(),
            remote_repository_id: remote_account_id.to_owned(),
            display_name: display_name.to_owned(),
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

#[tokio::test]
async fn a_first_listing_for_an_account_seeds_the_default_presets() {
    let fixture = fixture().await;

    let page = list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();

    let seeded = page.views.len() + page.rejected.len();
    assert_eq!(
        seeded,
        store::DEFAULT_PRESET_COUNT,
        "the first listing must seed exactly the default preset set"
    );
    assert!(
        !page.rejected.is_empty(),
        "every seeded preset uses a predicate the schema does not support yet"
    );
    for rejection in &page.rejected {
        assert_eq!(rejection.origin, SavedPrViewOrigin::Preset, "{}", rejection.name);
        assert!(
            rejection.reason.contains(store::UNSUPPORTED_PREDICATE_MESSAGE),
            "{}",
            rejection.reason
        );
    }
    assert_eq!(page.limit, SAVED_PR_VIEW_LIST_LIMIT);
}

#[tokio::test]
async fn a_second_listing_does_not_clobber_a_user_edit_to_a_preset() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let first = list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
    assert_eq!(first.rejected.len(), store::DEFAULT_PRESET_COUNT);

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

    let second = list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
    let surviving: Vec<_> = second.views.iter().filter(|view| view.id == preset_id).collect();
    assert_eq!(surviving.len(), 1, "the edited preset must survive a re-listing");
    assert_eq!(surviving[0].name, "renamed preset");
    assert_eq!(surviving[0].origin, SavedPrViewOrigin::Preset);
    assert_eq!(second.views.len() + second.rejected.len(), store::DEFAULT_PRESET_COUNT);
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
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
    let owned: Vec<_> = owner_page.views.iter().filter(|view| view.id == created.id).collect();
    assert_eq!(owned.len(), 1);

    let other_page =
        list_saved_pr_views_impl(&fixture.store, fixture.account_b.clone()).await.unwrap();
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

    let before = list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
    assert_eq!(before.views.iter().filter(|view| view.id == created.id).count(), 1);

    delete_saved_pr_view_impl(&fixture.store, fixture.account_a.clone(), created.id.clone())
        .await
        .unwrap();

    let after = list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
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
        list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
    assert_eq!(still_there.views.iter().filter(|view| view.id == created.id).count(), 1);
}

#[tokio::test]
async fn reordering_from_another_account_is_a_typed_refusal() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let created = upsert_saved_pr_view_impl(
        &fixture.store,
        fixture.account_a.clone(),
        supported_input("account a ordering", 0),
        &clock,
    )
    .await
    .unwrap();

    let error = reorder_saved_pr_views_impl(
        &fixture.store,
        fixture.account_b.clone(),
        vec![created.id.clone()],
        &clock,
    )
    .await
    .expect_err("a cross-account reorder must not silently succeed");
    assert!(matches!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::OrderIncomplete { .. }
            | SavedPrViewRejection::NotOwnedByAccount { .. }
    ));
}

#[tokio::test]
async fn a_reorder_that_omits_an_owned_view_is_refused() {
    let fixture = fixture().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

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

    let error = reorder_saved_pr_views_impl(
        &fixture.store,
        fixture.account_a.clone(),
        ids[..2].to_vec(),
        &clock,
    )
    .await
    .expect_err("a partial order must be refused");
    assert!(matches!(
        expect_saved_view_rejection(error),
        SavedPrViewRejection::OrderIncomplete { .. }
    ));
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
async fn a_reorder_survives_a_reopen_of_the_store() {
    let dir = TempDir::new().unwrap();
    let app_data_dir = dir.path().join("app_data");
    let clock = TestClock::new(BASE_TIMESTAMP);

    let prepared = {
        let store = Arc::new(open_app_sql_store(&app_data_dir).unwrap());
        let (account_id, _repository_id) =
            register_account(&store, ACCOUNT_A_REMOTE, CREDENTIAL_A, "octocat/alpha").await;
        let account = account_id.as_str().to_owned();

        let mut ids = Vec::new();
        for (index, name) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
            let created = upsert_saved_pr_view_impl(
                &store,
                account.clone(),
                supported_input(name, index as i32),
                &clock,
            )
            .await
            .unwrap();
            ids.push(created.id);
        }
        assert_eq!(ids.len(), 3);

        let mut reversed = ids.clone();
        reversed.reverse();
        reorder_saved_pr_views_impl(&store, account.clone(), reversed.clone(), &clock)
            .await
            .unwrap();

        let before = list_saved_pr_views_impl(&store, account.clone()).await.unwrap();
        let ordered: Vec<String> = before.views.iter().map(|view| view.id.clone()).collect();
        assert_eq!(ordered, reversed);

        (account, reversed)
    };

    let (account, expected) = prepared;
    let reopened = Arc::new(open_app_sql_store(&app_data_dir).unwrap());
    let page = list_saved_pr_views_impl(&reopened, account).await.unwrap();
    let ordered: Vec<String> = page.views.iter().map(|view| view.id.clone()).collect();
    assert_eq!(ordered.len(), expected.len());
    assert!(!ordered.is_empty(), "a reopened listing with no rows cannot prove an order");
    assert_eq!(ordered, expected);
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

    let owner = list_saved_pr_views_impl(&fixture.store, fixture.account_a.clone()).await.unwrap();
    let kept: Vec<_> = owner.views.iter().filter(|view| view.id == created.id).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "belongs to a");
}

#[tokio::test]
async fn an_unknown_provider_account_is_refused_rather_than_listed_empty() {
    let fixture = fixture().await;
    let absent = RecordId::generate().unwrap().as_str().to_owned();

    let error = list_saved_pr_views_impl(&fixture.store, absent)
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
