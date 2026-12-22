#[path = "support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

// see NGG-236

use shared_errors::{Error, SavedPrViewRejection};
use shared_types::{PrQuery, PrQueryRange, PrQueryReview, PrQueryState};
use store::{
    DEFAULT_PRESET_COUNT, PRESET_ASSIGNED_TO_ME_NAME, PRESET_ASSIGNED_TO_ME_SLOT,
    PULL_REQUEST_LIST_LIMIT, PresetSeedOutcome, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestReviewDecision, PullRequestState, RecordId, SqlStore,
    parse_persisted_filter, preset_id,
};

use crate::sql_support::{
    BASE_TIMESTAMP, open_store, provider_account, provider_repository, pull_request, saved_pr_view,
    scratch, seeded_id, seeded_oid,
};

const FIRST_REPOSITORY_SEED: &str = "d4";
const SECOND_REPOSITORY_SEED: &str = "d5";
const SECOND_REMOTE_REPOSITORY_ID: &str = "99002";
const SECOND_REPOSITORY_DISPLAY_NAME: &str = "exploshot/other";
const OTHER_ACCOUNT_SEED: &str = "e2";
const OTHER_REMOTE_ACCOUNT_ID: &str = "other-account";
const ONE_ROW: usize = 1;

async fn seed_provider(store: &SqlStore) {
    store.upsert_provider_account(provider_account()).await.expect("provider account written");
    store
        .seed_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
}

async fn seed_two_accounts(store: &SqlStore) -> (ProviderAccountRecord, ProviderAccountRecord) {
    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id(OTHER_ACCOUNT_SEED);
    account2.remote_account_id = OTHER_REMOTE_ACCOUNT_ID.to_string();
    store.upsert_provider_account(account1.clone()).await.expect("account1");
    store.upsert_provider_account(account2.clone()).await.expect("account2");
    (account1, account2)
}

async fn owned_view_count(store: &SqlStore, account_id: &RecordId) -> usize {
    let owned = store
        .load_saved_pr_views_owned_by_account(account_id.clone())
        .await
        .expect("owned views listed");
    owned.views.len() + owned.rejected.len()
}

fn second_repository() -> ProviderRepositoryRecord {
    let mut record = provider_repository();
    record.id = seeded_id(SECOND_REPOSITORY_SEED);
    record.remote_repository_id = SECOND_REMOTE_REPOSITORY_ID.to_string();
    record.display_name = SECOND_REPOSITORY_DISPLAY_NAME.to_string();
    record.full_path = SECOND_REPOSITORY_DISPLAY_NAME.to_string();
    record
}

fn pull_request_for(
    id_seed: &str,
    number: i32,
    author: Option<&str>,
    labels: Option<&[&str]>,
    state: PullRequestState,
    repository_id: &RecordId,
) -> PullRequestRecord {
    let mut record = pull_request(&seeded_oid("aa"));
    record.id = seeded_id(id_seed);
    record.provider_repository_id = repository_id.clone();
    record.remote_pull_request_id = format!("pr-{id_seed}");
    record.number = number;
    record.title = format!("pull request {number}");
    record.state = state;
    record.author = author.map(str::to_string);
    record.labels = labels.map(|values| values.iter().map(|value| value.to_string()).collect());
    record
}

async fn write(store: &SqlStore, record: &PullRequestRecord) {
    store.upsert_pull_request(record.clone()).await.expect("pull request written");
}

async fn matching(store: &SqlStore, filter: &PrQuery) -> Vec<PullRequestRecord> {
    store
        .list_pull_requests_matching_filter(filter.clone())
        .await
        .expect("filtered pull requests")
        .pull_requests
}

async fn population(store: &SqlStore, repository_id: &RecordId) -> usize {
    store.list_pull_requests(repository_id.clone()).await.expect("population").len()
}

async fn population_exceeds_list_limit(store: &SqlStore, repository_id: &RecordId) -> bool {
    let overflow = format!("list exceeds {PULL_REQUEST_LIST_LIMIT} records");
    matches!(
        store.list_pull_requests(repository_id.clone()).await,
        Err(Error::Store { detail, .. }) if detail == overflow
    )
}

async fn seed_many(store: &SqlStore, repository_id: &RecordId, count: usize) {
    let head = seeded_oid("aa");
    for index in 1..=count {
        let mut record = pull_request(&head);
        record.id = RecordId::parse(&format!("{index:032x}")).expect("record id");
        record.provider_repository_id = repository_id.clone();
        record.remote_pull_request_id = format!("pr-{index}");
        record.number = i32::try_from(index).expect("number");
        record.title = format!("pull request {index}");
        write(store, &record).await;
    }
}

async fn seed_presets(store: &SqlStore, account: &ProviderAccountRecord, seeded_at: i64) -> usize {
    match store.seed_default_presets_once(account.clone(), seeded_at).await.expect("presets seeded")
    {
        PresetSeedOutcome::Performed(seed) => seed.seeded.len(),
        other => panic!("default presets must be seeded for a fresh account, got {other:?}"),
    }
}

#[tokio::test]
async fn a_label_needle_containing_percent_is_treated_literally() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first =
        pull_request_for("35", 1, None, Some(&["bug%fix"]), PullRequestState::Open, &repository_id);
    let second =
        pull_request_for("36", 2, None, Some(&["bugXfix"]), PullRequestState::Open, &repository_id);
    let seeded = [&first, &second];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len());

    let matched = matching(&store, &PrQuery::Label("bug%fix".to_string())).await;
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));
}

#[tokio::test]
async fn a_compound_query_combines_or_inside_and() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first = pull_request_for(
        "41",
        1,
        Some("alice"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repository_id,
    );
    let second = pull_request_for(
        "42",
        2,
        Some("bob"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repository_id,
    );
    let merged = pull_request_for(
        "43",
        3,
        Some("alice"),
        Some(&["blocked"]),
        PullRequestState::Merged,
        &repository_id,
    );
    let unlabeled = pull_request_for(
        "44",
        4,
        Some("alice"),
        Some(&["other"]),
        PullRequestState::Open,
        &repository_id,
    );
    let outsider = pull_request_for(
        "45",
        5,
        Some("carol"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repository_id,
    );
    let seeded = [&first, &second, &merged, &unlabeled, &outsider];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len() - 1);

    let filter = PrQuery::And(vec![
        PrQuery::Or(vec![PrQuery::Author("alice".to_string()), PrQuery::Author("bob".to_string())]),
        PrQuery::State(PrQueryState::Open),
        PrQuery::Label("blocked".to_string()),
    ]);
    let matched = matching(&store, &filter).await;
    assert_eq!(matched.len(), 2);
    let mut authors: Vec<&str> = matched.iter().filter_map(|row| row.author.as_deref()).collect();
    authors.sort();
    assert_eq!(authors, vec!["alice", "bob"]);
}

#[tokio::test]
async fn two_accounts_may_each_have_a_view_with_the_same_name() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (account1, account2) = seed_two_accounts(&store).await;

    let shared_name = "Assigned to me";
    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = shared_name.to_string();
    store.upsert_saved_pr_view(view1.clone()).await.expect("view1 saved");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = shared_name.to_string();
    store.upsert_saved_pr_view(view2.clone()).await.expect("view2 saved");

    let loaded1 =
        store.load_saved_pr_views_for_account(account1.id.clone()).await.expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);
    assert_eq!(loaded1.views.first().map(|v| &v.id), Some(&view1.id));

    let loaded2 =
        store.load_saved_pr_views_for_account(account2.id.clone()).await.expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 1);
    assert_eq!(loaded2.views.first().map(|v| &v.id), Some(&view2.id));
}

#[tokio::test]
async fn a_saved_view_survives_a_store_reopen() {
    let directory = scratch();
    let account = provider_account();
    let view = {
        let store = open_store(directory.path());
        store.upsert_provider_account(account.clone()).await.expect("account");
        let mut view = saved_pr_view(Some(&account.id));
        view.id = seeded_id("fa");
        view.name = "Reopen Persistence".to_string();
        view.filter = PrQuery::State(PrQueryState::Open);
        view.sort_order = 42;
        store.upsert_saved_pr_view(view.clone()).await.expect("view saved");
        view
    };

    let reopened = open_store(directory.path());
    let loaded = reopened
        .find_saved_pr_view_for_account(account.id.clone(), view.id.clone())
        .await
        .expect("view query after reopen")
        .expect("view loaded after reopen");
    assert_eq!(loaded.id, view.id);
    assert_eq!(loaded.provider_account_id, view.provider_account_id);
    assert_eq!(loaded.name, view.name);
    assert_eq!(loaded.filter, view.filter);
    assert_eq!(loaded.sort_order, view.sort_order);
    assert_eq!(loaded.updated_at, view.updated_at);
}

#[tokio::test]
async fn a_saved_view_matching_more_than_the_list_limit_reports_truncation() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let account = provider_account();
    let repo = provider_repository();

    let target_count = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit") + 1;
    seed_many(&store, &repo.id, target_count).await;
    assert!(population_exceeds_list_limit(&store, &repo.id).await);

    let mut view = saved_pr_view(Some(&account.id));
    view.id = seeded_id("fb");
    view.name = "All Open PRs".to_string();
    view.filter = PrQuery::State(PrQueryState::Open);
    store.upsert_saved_pr_view(view.clone()).await.expect("view saved");

    let matches = store
        .list_pull_requests_matching_saved_view(account.id.clone(), view.id.clone())
        .await
        .expect("matched prs");
    assert_eq!(
        matches.pull_requests.len(),
        usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit")
    );
    assert!(matches.truncated);
}

#[tokio::test]
async fn negated_compound_queries_keep_rows_with_a_known_false_child() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let closed_unknown = pull_request_for("e5", 1, None, None, PullRequestState::Closed, &repo.id);
    let open_unknown = pull_request_for("e6", 2, None, None, PullRequestState::Open, &repo.id);
    let mut open_conflicting =
        pull_request_for("e7", 3, None, None, PullRequestState::Open, &repo.id);
    open_conflicting.facts.has_conflict = Some(true);
    let mut open_clear = pull_request_for("e8", 4, None, None, PullRequestState::Open, &repo.id);
    open_clear.facts.has_conflict = Some(false);
    for record in [&closed_unknown, &open_unknown, &open_conflicting, &open_clear] {
        write(&store, record).await;
    }
    assert!(population(&store, &repo.id).await >= 4);

    let not_both = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::HasConflict(true),
        PrQuery::State(PrQueryState::Open),
    ])));
    let matched = matching(&store, &not_both).await;
    assert_eq!(matched.len(), 3);
    assert!(matched.iter().any(|record| record.id == closed_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_clear.id));

    let not_either = PrQuery::Not(Box::new(PrQuery::Or(vec![
        PrQuery::HasConflict(true),
        PrQuery::State(PrQueryState::Closed),
    ])));
    let matched = matching(&store, &not_either).await;
    assert_eq!(matched.len(), 2);
    assert!(matched.iter().any(|record| record.id == open_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_clear.id));
}

#[tokio::test]
async fn unknown_data_never_matches_a_predicate_so_its_negation_includes_it() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut approved =
        pull_request_for("f1", 1, Some("Alice"), Some(&["bug"]), PullRequestState::Open, &repo.id);
    approved.title = "Fix Parser".to_string();
    approved.review_decision = Some(PullRequestReviewDecision::Approved);
    approved.facts.head_ref_name = Some("feat/a".to_string());
    approved.facts.created_at = Some(100);
    approved.display.comment_count = Some(5);
    let unknown = pull_request_for("f2", 2, None, None, PullRequestState::Open, &repo.id);
    let mut changes =
        pull_request_for("f3", 3, Some("bob"), Some(&[]), PullRequestState::Open, &repo.id);
    changes.review_decision = Some(PullRequestReviewDecision::ChangesRequested);
    changes.facts.head_ref_name = Some("feat/c".to_string());
    changes.facts.created_at = Some(300);
    changes.display.comment_count = Some(1);
    let mut required =
        pull_request_for("f4", 4, Some("bob"), Some(&["bug"]), PullRequestState::Open, &repo.id);
    required.review_decision = Some(PullRequestReviewDecision::ReviewRequired);
    required.facts.head_ref_name = Some("feat/d".to_string());
    required.facts.created_at = Some(200);
    required.display.comment_count = Some(9);
    let seeded = [&approved, &unknown, &changes, &required];
    for record in seeded {
        write(&store, record).await;
    }
    assert!(population(&store, &repo.id).await >= seeded.len());

    let not = |query: PrQuery| PrQuery::Not(Box::new(query));
    let created_from_150 = PrQueryRange { min: Some(150), max: None };
    let comments_up_to_5 = PrQueryRange { min: None, max: Some(5) };
    let created_up_to_100 = PrQueryRange { min: None, max: Some(100) };
    let cases = [
        (PrQuery::Author("alice".to_string()), vec![1]),
        (not(PrQuery::Author("alice".to_string())), vec![4, 3, 2]),
        (PrQuery::TitleContains("fix parser".to_string()), vec![1]),
        (not(PrQuery::HeadBranch("feat/a".to_string())), vec![4, 3, 2]),
        (PrQuery::Created(created_from_150), vec![4, 3]),
        (not(PrQuery::Created(created_from_150)), vec![2, 1]),
        (PrQuery::Comments(comments_up_to_5), vec![3, 1]),
        (PrQuery::Review(PrQueryReview::Approved), vec![1]),
        (PrQuery::Review(PrQueryReview::Required), vec![4]),
        (PrQuery::Review(PrQueryReview::None), vec![2]),
        (PrQuery::HasLabel(true), vec![4, 1]),
        (PrQuery::HasLabel(false), vec![3]),
        (not(PrQuery::HasLabel(true)), vec![3, 2]),
        (
            PrQuery::Or(vec![
                PrQuery::Author("bob".to_string()),
                PrQuery::Created(created_up_to_100),
            ]),
            vec![4, 3, 1],
        ),
        (
            not(PrQuery::Or(vec![
                PrQuery::Author("bob".to_string()),
                PrQuery::HeadBranch("feat/a".to_string()),
            ])),
            vec![2],
        ),
        (not(PrQuery::IsDraft(true)), vec![4, 3, 2, 1]),
    ];
    assert!(cases.len() >= 16);
    for (query, expected) in cases {
        let numbers: Vec<i32> =
            matching(&store, &query).await.iter().map(|record| record.number).collect();
        assert_eq!(numbers, expected, "{query:?}");
    }
}

#[tokio::test]
async fn a_legacy_provider_repository_equals_view_matches_its_repository() {
    const LEGACY_REPO_VIEW_SEED: &str = "77";
    const LEGACY_REPO_VIEW_NAME: &str = "Legacy Repo View";

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let repo1 = provider_repository();
    let repo2 = second_repository();
    store.seed_provider_repository(repo1.clone()).await.expect("repo1");
    store.seed_provider_repository(repo2.clone()).await.expect("repo2");

    let pr1 = pull_request_for("d1", 1, Some("alice"), None, PullRequestState::Open, &repo1.id);
    let pr2 = pull_request_for("d2", 2, Some("bob"), None, PullRequestState::Open, &repo2.id);
    write(&store, &pr1).await;
    write(&store, &pr2).await;

    let legacy_view_id = seeded_id(LEGACY_REPO_VIEW_SEED);
    let legacy_filter_json = format!(r#"{{"provider_repository_equals":"{}"}}"#, repo1.id.as_str());
    let decoded = parse_persisted_filter(&legacy_filter_json).expect("legacy filter decoded");
    assert_eq!(decoded, PrQuery::RepoIdEquals(repo1.id.as_str().to_string()));

    let mut legacy_view = saved_pr_view(Some(&account.id));
    legacy_view.id = legacy_view_id.clone();
    legacy_view.name = LEGACY_REPO_VIEW_NAME.to_string();
    legacy_view.filter = decoded;
    store.upsert_saved_pr_view(legacy_view).await.expect("legacy view saved");

    let loaded =
        store.load_saved_pr_views_for_account(account.id.clone()).await.expect("loaded views");
    assert_eq!(loaded.views.len(), 1);
    assert_eq!(loaded.views[0].id, legacy_view_id);
    assert_eq!(loaded.views[0].filter, PrQuery::RepoIdEquals(repo1.id.as_str().to_string()));

    let matches = store
        .list_pull_requests_matching_saved_view(account.id.clone(), legacy_view_id.clone())
        .await
        .expect("evaluated legacy repo view");
    assert_eq!(matches.pull_requests.len(), 1);
    assert_eq!(matches.pull_requests[0].id, pr1.id);
    assert_eq!(matches.pull_requests[0].provider_repository_id, repo1.id);
}

#[tokio::test]
async fn seeding_default_presets_skips_name_owned_by_user_view() {
    const USER_VIEW_SEED: &str = "89";

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let mut user_view = saved_pr_view(Some(&account.id));
    user_view.id = seeded_id(USER_VIEW_SEED);
    user_view.name = PRESET_ASSIGNED_TO_ME_NAME.to_string();
    user_view.filter = PrQuery::State(PrQueryState::Open);
    store.upsert_saved_pr_view(user_view.clone()).await.expect("user view saved");

    let seeded = match store
        .seed_default_presets_once(account.clone(), BASE_TIMESTAMP)
        .await
        .expect("seed presets succeeds")
    {
        PresetSeedOutcome::Performed(seed) => seed,
        other => panic!("presets must seed around the user view, got {other:?}"),
    };
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT - 1);
    assert_eq!(seeded.skipped.len(), 1);

    let assigned_preset_id =
        preset_id(&account.id, PRESET_ASSIGNED_TO_ME_SLOT).expect("assigned id");
    assert!(seeded.seeded.iter().all(|v| v.id != assigned_preset_id));
    assert_eq!(seeded.skipped[0].id, assigned_preset_id);
    assert_eq!(seeded.skipped[0].name, PRESET_ASSIGNED_TO_ME_NAME);

    let found_user_view = store
        .find_saved_pr_view_for_account(account.id.clone(), user_view.id.clone())
        .await
        .expect("query user view")
        .expect("user view exists");
    assert_eq!(found_user_view.name, PRESET_ASSIGNED_TO_ME_NAME);
    assert_eq!(found_user_view.filter, PrQuery::State(PrQueryState::Open));
}

#[tokio::test]
async fn recorded_preset_seeding_does_not_repeat_after_every_view_is_deleted() {
    const SEEDED_AT: i64 = BASE_TIMESTAMP;

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    assert_eq!(seed_presets(&store, &account, SEEDED_AT).await, DEFAULT_PRESET_COUNT);

    let before = store
        .load_saved_pr_views_owned_by_account(account.id.clone())
        .await
        .expect("listing after the seed");
    let owned: Vec<String> = before
        .views
        .iter()
        .map(|view| view.id.as_str().to_string())
        .chain(before.rejected.iter().map(|failure| failure.id.clone()))
        .collect();
    assert_eq!(owned.len(), DEFAULT_PRESET_COUNT);

    for raw in &owned {
        let id = RecordId::parse(raw).expect("owned view id");
        store.delete_saved_pr_view(account.id.clone(), id).await.expect("view deleted");
    }

    let second = store
        .seed_default_presets_once(account.clone(), SEEDED_AT + 1)
        .await
        .expect("second seed once");
    assert!(
        matches!(second, PresetSeedOutcome::AlreadySeeded),
        "a recorded seed must not run again"
    );

    assert_eq!(owned_view_count(&store, &account.id).await, 0);
}

#[tokio::test]
async fn github_branch_child_matches_both_stack_views_without_provider_entry() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut parent =
        pull_request_for("e9", 1, Some("octocat"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("feature-parent".to_string());
    parent.facts.base_ref_name = Some("main".to_string());
    let mut child =
        pull_request_for("ea", 2, Some("another"), None, PullRequestState::Open, &repo.id);
    child.facts.head_ref_name = Some("feature-child".to_string());
    child.facts.base_ref_name = Some("feature-parent".to_string());
    write(&store, &parent).await;
    write(&store, &child).await;
    assert!(population(&store, &repo.id).await >= 2);
    let on_mine = matching(&store, &PrQuery::StackedOnMyBranches("octocat".to_string())).await;
    assert_eq!(on_mine.len(), 1);
    assert_eq!(on_mine[0].id, child.id);
    let stacked = matching(&store, &PrQuery::IsStacked(true)).await;
    assert_eq!(stacked.len(), 1);
    assert_eq!(stacked[0].id, child.id);

    let cached = store
        .find_pull_request(child.id.clone())
        .await
        .expect("cached child lookup")
        .expect("cached child");
    write(&store, &cached).await;
    parent.state = PullRequestState::Closed;
    write(&store, &parent).await;
    assert!(population(&store, &repo.id).await >= 2);
    assert!(matching(&store, &PrQuery::IsStacked(true)).await.is_empty());
}

#[tokio::test]
async fn account_scoped_upsert_rejects_a_record_that_transfers_an_existing_view() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (account, other_account) = seed_two_accounts(&store).await;

    let original = saved_pr_view(Some(&account.id));
    store
        .upsert_saved_pr_view_for_account(account.id.clone(), original.clone())
        .await
        .expect("original view saved");

    let mut transferred = original.clone();
    transferred.provider_account_id = Some(other_account.id.clone());
    let result = store.upsert_saved_pr_view_for_account(account.id.clone(), transferred).await;
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == original.id.as_str()
    ));

    let stored = store
        .find_saved_pr_view(original.id.clone())
        .await
        .expect("view lookup")
        .expect("original view retained");
    assert_eq!(stored, original);
    assert_eq!(owned_view_count(&store, &account.id).await, ONE_ROW);
    assert_eq!(owned_view_count(&store, &other_account.id).await, 0);
}
