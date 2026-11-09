// see NGG-44

use shared_types::{PrQuery, PrQueryState};

use crate::sql_support::{
    open_store, provider_account, provider_repository, pull_request, saved_pr_view, scratch,
    seeded_id, seeded_oid,
};

const LEGACY_VIEW_POPULATION: usize = 1;
const LEGACY_MATCH_POPULATION: usize = 1;
const SHARED_NAME_VIEW_POPULATION: usize = 2;

#[tokio::test]
async fn the_store_scopes_name_uniqueness_per_account() {
    let directory = scratch();
    let store = open_store(directory.path());

    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    store.upsert_provider_account(account1.clone()).await.expect("account1");
    store.upsert_provider_account(account2.clone()).await.expect("account2");

    let shared_name = "Assigned to me";

    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = shared_name.to_string();
    store.upsert_saved_pr_view(view1).await.expect("view1 for account1 inserted");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = shared_name.to_string();
    store
        .upsert_saved_pr_view(view2)
        .await
        .expect("view2 for account2 with same name now succeeds");

    const SCOPED_VIEWS_COUNT: usize = 2;
    let all = store.load_saved_pr_views().await.expect("loaded views");
    assert_eq!(all.views.len(), SCOPED_VIEWS_COUNT);

    let mut duplicate_for_account1 = saved_pr_view(Some(&account1.id));
    duplicate_for_account1.id = seeded_id("f3");
    duplicate_for_account1.name = shared_name.to_string();
    let duplicate_result = store.upsert_saved_pr_view(duplicate_for_account1).await;
    assert!(duplicate_result.is_err(), "duplicate name in same account must fail");
}

#[tokio::test]
async fn an_unscoped_view_is_evaluable_for_an_account() {
    let directory = scratch();
    let store = open_store(directory.path());

    let account = provider_account();
    let repository = provider_repository();
    store.upsert_provider_account(account.clone()).await.expect("account inserted");
    store.upsert_provider_repository(repository).await.expect("repository inserted");

    let pr1 = pull_request(&seeded_oid("a1"));
    let mut pr2 = pull_request(&seeded_oid("a2"));
    pr2.id = seeded_id("92");
    pr2.number = 2;
    pr2.remote_pull_request_id = "pr-23".to_string();
    pr2.state = store::PullRequestState::Closed;
    store.upsert_pull_request(pr1.clone()).await.expect("pull request 1");
    store.upsert_pull_request(pr2).await.expect("pull request 2");

    let pre_view_id = seeded_id("41");
    let mut unscoped_view = saved_pr_view(None);
    unscoped_view.id = pre_view_id.clone();
    unscoped_view.name = "legacy open prs".to_string();
    unscoped_view.filter = PrQuery::State(PrQueryState::Open);
    unscoped_view.sort_order = 0;
    store.upsert_saved_pr_view(unscoped_view).await.expect("unscoped view inserted");

    let loaded = store
        .load_saved_pr_views_for_account(account.id.clone())
        .await
        .expect("loaded for account");
    assert_eq!(loaded.views.len(), LEGACY_VIEW_POPULATION);
    assert_eq!(loaded.views[0].id, pre_view_id);
    assert_eq!(loaded.views[0].provider_account_id, None);

    let matched = store
        .list_pull_requests_matching_saved_view(account.id.clone(), pre_view_id)
        .await
        .expect("evaluated saved view");
    assert_eq!(matched.pull_requests.len(), LEGACY_MATCH_POPULATION);
    assert_eq!(matched.pull_requests[0].id, pr1.id);
    assert!(!matched.truncated);
}

#[tokio::test]
async fn an_unscoped_view_and_an_account_scoped_view_may_share_the_same_name() {
    let directory = scratch();
    let store = open_store(directory.path());

    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account inserted");

    let shared_name = "Common View";

    let mut unscoped_view = saved_pr_view(None);
    unscoped_view.id = seeded_id("61");
    unscoped_view.name = shared_name.to_string();
    store.upsert_saved_pr_view(unscoped_view).await.expect("unscoped view inserted");

    let mut scoped_view = saved_pr_view(Some(&account.id));
    scoped_view.id = seeded_id("62");
    scoped_view.name = shared_name.to_string();
    store.upsert_saved_pr_view(scoped_view).await.expect("scoped view inserted");

    let all_views = store.load_saved_pr_views().await.expect("loaded views");
    assert_eq!(all_views.views.len(), SHARED_NAME_VIEW_POPULATION);

    let mut second_unscoped = saved_pr_view(None);
    second_unscoped.id = seeded_id("63");
    second_unscoped.name = shared_name.to_string();
    let second_unscoped_result = store.upsert_saved_pr_view(second_unscoped).await;
    assert!(second_unscoped_result.is_err());
}
