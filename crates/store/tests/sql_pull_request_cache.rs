// see NGG-226

use std::collections::HashSet;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::Error;
use shared_types::{
    PullRequestDisplay, PullRequestLabelDisplay, PullRequestReviewerDisplay,
    PullRequestReviewerDisplayKind,
};
use store::{
    CredentialReference, PROVIDER_REPOSITORY_LIST_LIMIT, PULL_REQUEST_LIST_LIMIT,
    ProviderAccountRecord, ProviderRepositoryRecord, PullRequestCacheRegistration,
    PullRequestState, PullRequestSyncScope, RecordId, ReviewDraftState, StoredDeployment,
    StoredProviderKind, list_provider_accounts, list_provider_repositories,
    list_pull_request_cache_targets, open_app_sql_store, read_pull_request_cache,
    read_pull_request_cache_filtered, rebind_pull_request_cache_account,
    register_pull_request_cache,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    draft_comment, open_in, provider_account, provider_repository, pull_request, review_draft,
    scratch, seed_chain, seeded_id, seeded_oid,
};

const ACCOUNT_LOGIN: &str = "octocat";
const OTHER_LOGIN: &str = "hubot";
const CACHE_REVISION_QUERY: &str =
    "SELECT revision FROM pull_request_cache_revision WHERE provider_repository_id = ?1";
const FLOW_OBSERVATION_STEP_SECONDS: i64 = 10;

#[test]
fn provider_display_survives_cache_reopen_and_old_rows_remain_unavailable() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let legacy_rows = diesel::update(pr_dsl::pull_request)
        .set(pr_dsl::display_json.eq(None::<String>))
        .execute(&mut connection)
        .expect("legacy row without display payload");
    assert!(legacy_rows >= 1);
    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let old = read_pull_request_cache(&mut connection, &scope, None).expect("old cache row");
    assert!(!old.items.is_empty());
    assert_eq!(old.items[0].display, PullRequestDisplay::default());

    let mut record = pull_request(&head);
    record.display = PullRequestDisplay {
        draft: Some(false),
        head_branch: Some("feature/cache".to_owned()),
        base_branch: Some("main".to_owned()),
        ci_rollup: Some("success".to_owned()),
        ci_success_count: Some(2),
        ci_failure_count: Some(0),
        ci_pending_count: Some(1),
        reviewers: Some(vec![PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: "reviewer".to_owned(),
            avatar_url: Some("https://example.com/reviewer.png".to_owned()),
        }]),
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
    };
    store::upsert_pull_request(&mut connection, &record).expect("write display");
    drop(connection);
    let mut reopened = open_in(directory.path());
    let snapshot = read_pull_request_cache(&mut reopened, &scope, None).expect("reopened cache");
    assert!(!snapshot.items.is_empty());
    let restored = snapshot.items.iter().find(|item| item.id == record.id).expect("record");
    assert_eq!(restored.display, record.display);
}

#[test]
fn cached_reviewer_without_kind_remains_readable_as_unavailable() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    let mut record = pull_request(&head);
    record.display.reviewers = Some(vec![PullRequestReviewerDisplay {
        kind: Some(PullRequestReviewerDisplayKind::User),
        login: "platform".to_owned(),
        avatar_url: None,
    }]);
    store::upsert_pull_request(&mut connection, &record).expect("write display");
    let mut old_display = serde_json::to_value(&record.display).expect("display JSON");
    let reviewers = old_display["reviewers"].as_array_mut().expect("reviewer array");
    assert!(!reviewers.is_empty());
    reviewers[0].as_object_mut().expect("reviewer object").remove("kind").expect("kind field");
    let old_json = serde_json::to_string(&old_display).expect("old display JSON");
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let updated = diesel::update(pr_dsl::pull_request.filter(pr_dsl::id.eq(record.id.clone())))
        .set(pr_dsl::display_json.eq(Some(old_json)))
        .execute(&mut connection)
        .expect("write old display JSON");
    assert!(updated >= 1);
    assert_eq!(updated, 1);
    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let snapshot = read_pull_request_cache(&mut connection, &scope, None).expect("read old cache");
    assert!(!snapshot.items.is_empty());
    let restored = snapshot.items.iter().find(|item| item.id == record.id).expect("record");
    let reviewers = restored.display.reviewers.as_ref().expect("reviewers");
    assert!(!reviewers.is_empty());
    assert_eq!(reviewers[0].login, "platform");
    assert_eq!(reviewers[0].kind, None);
}

#[test]
fn invalid_provider_display_counts_and_colors_are_rejected_before_cache_write() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    let mut record = pull_request(&head);
    record.display.comment_count = Some(-1);
    assert!(matches!(
        store::upsert_pull_request(&mut connection, &record),
        Err(Error::Validation { .. })
    ));
    record.display.comment_count = None;
    record.display.labels = Some(vec![PullRequestLabelDisplay {
        name: "ready".to_owned(),
        color: Some("#nothex".to_owned()),
    }]);
    assert!(!record.display.labels.as_ref().expect("labels").is_empty());
    assert!(matches!(
        store::upsert_pull_request(&mut connection, &record),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn pull_request_listing_reports_overflow_to_review_precompute() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    connection.batch_execute("DELETE FROM pull_request;").expect("clear seeded pull request");
    let repository_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED);
    let expected_rows = PULL_REQUEST_LIST_LIMIT + 1;
    use store::sql_schema::pull_request::dsl as pr_dsl;
    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for number in 1..=expected_rows {
                diesel::insert_into(pr_dsl::pull_request)
                    .values((
                        pr_dsl::id.eq(RecordId::generate().expect("record id")),
                        pr_dsl::provider_repository_id.eq(&repository_id),
                        pr_dsl::remote_pull_request_id.eq(format!("pr-{number}")),
                        pr_dsl::number.eq(i32::try_from(number).expect("fixture number")),
                        pr_dsl::title.eq("title"),
                        pr_dsl::state.eq(PullRequestState::Open),
                        pr_dsl::head_oid.eq(head.clone()),
                        pr_dsl::fetched_at.eq(BASE_TIMESTAMP),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
        .expect("seed pull requests");

    let population: i64 = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&repository_id))
        .count()
        .get_result(&mut connection)
        .expect("pull request population");
    assert_eq!(population, expected_rows);
    assert!(population > PULL_REQUEST_LIST_LIMIT);

    let result = store::list_pull_requests(&mut connection, &repository_id);
    assert!(matches!(
        result,
        Err(Error::Store { operation: "pull_request_list", detail, .. })
            if detail.contains("list exceeds")
    ));
}

#[derive(diesel::QueryableByName)]
struct CacheRevisionRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    revision: i64,
}

fn cache_revision(connection: &mut SqliteConnection, repository_id: &RecordId) -> i64 {
    diesel::sql_query(CACHE_REVISION_QUERY)
        .bind::<diesel::sql_types::Text, _>(repository_id.as_str())
        .get_result::<CacheRevisionRow>(connection)
        .expect("cache revision row")
        .revision
}

#[test]
fn state_only_upsert_advances_pr_flow_sync_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("aa"));
    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let initial =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).unwrap();
    let mut record = store::find_pull_request(
        &mut connection,
        &seeded_id(crate::sql_support::PULL_REQUEST_ID_SEED),
    )
    .unwrap()
    .unwrap();
    assert_eq!(record.state, PullRequestState::Open);
    record.state = PullRequestState::Closed;
    store::upsert_pull_request(&mut connection, &record).unwrap();
    let current = store::find_pull_request_sync_state(&mut connection, &scope).unwrap().unwrap();
    assert_eq!(current.revision, initial.revision + 1);
    store::upsert_pull_request(&mut connection, &record).unwrap();
    let repeated = store::find_pull_request_sync_state(&mut connection, &scope).unwrap().unwrap();
    assert_eq!(repeated.revision, current.revision);
}

#[test]
fn fetched_at_only_upsert_advances_pr_flow_sync_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("aa"));
    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let initial =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).unwrap();
    let mut record = store::find_pull_request(
        &mut connection,
        &seeded_id(crate::sql_support::PULL_REQUEST_ID_SEED),
    )
    .unwrap()
    .unwrap();
    assert_eq!(record.fetched_at, BASE_TIMESTAMP);
    record.fetched_at += FLOW_OBSERVATION_STEP_SECONDS;
    store::upsert_pull_request(&mut connection, &record).unwrap();
    let current = store::find_pull_request_sync_state(&mut connection, &scope).unwrap().unwrap();
    assert_eq!(current.revision, initial.revision + 1);
    store::upsert_pull_request(&mut connection, &record).unwrap();
    let repeated = store::find_pull_request_sync_state(&mut connection, &scope).unwrap().unwrap();
    assert_eq!(repeated.revision, current.revision);
}

#[test]
fn test_registration_stable_first_repeat_and_rename_display() {
    let dir = scratch();
    let mut connection = open_in(dir.path());

    let initial_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "acct-100".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/first").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "repo-200".to_string(),
        display_name: "org/repo-initial".to_string(),
        full_path: "org/repo-initial".to_string(),
    };

    let first_result = register_pull_request_cache(&mut connection, &initial_registration).unwrap();
    assert_eq!(first_result.account.host.as_str(), "github.com");
    assert_eq!(first_result.account.remote_account_id, "acct-100");
    assert_eq!(first_result.repository.remote_repository_id, "repo-200");
    assert_eq!(first_result.repository.display_name, "org/repo-initial");

    let repeat_result =
        register_pull_request_cache(&mut connection, &initial_registration).unwrap();
    assert_eq!(repeat_result.account.id, first_result.account.id);
    assert_eq!(repeat_result.repository.id, first_result.repository.id);
    assert_eq!(repeat_result.repository.display_name, "org/repo-initial");

    let mut rename_registration = initial_registration.clone();
    rename_registration.display_name = "org/repo-renamed".to_string();
    rename_registration.full_path = "org/repo-renamed".to_string();
    let rename_result = register_pull_request_cache(&mut connection, &rename_registration).unwrap();
    assert_eq!(rename_result.account.id, first_result.account.id);
    assert_eq!(rename_result.repository.id, first_result.repository.id);
    assert_eq!(rename_result.repository.display_name, "org/repo-renamed");
    assert_eq!(rename_result.repository.full_path, "org/repo-renamed");

    let accounts = list_provider_accounts(&mut connection).unwrap();
    let expected_accounts = 1;
    assert_eq!(accounts.len(), expected_accounts);

    let listing = list_provider_repositories(&mut connection, &first_result.account.id).unwrap();
    assert!(!listing.has_more, "one registered repository cannot overflow the page");
    let repos = listing.repositories;
    let expected_repos = 1;
    assert_eq!(repos.len(), expected_repos);
    assert_eq!(repos[0].display_name, "org/repo-renamed");
    assert_eq!(repos[0].full_path, "org/repo-renamed");
}

#[test]
fn test_registration_mismatch_and_induced_rollback() {
    let dir = scratch();
    let mut connection = open_in(dir.path());

    let base_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "acct-mismatch".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/base").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "repo-mismatch".to_string(),
        display_name: "org/repo".to_string(),
        full_path: "org/repo".to_string(),
    };

    let registered = register_pull_request_cache(&mut connection, &base_registration).unwrap();
    assert_eq!(registered.account.remote_account_id, "acct-mismatch");

    let mut dep_mismatch = base_registration.clone();
    dep_mismatch.deployment = StoredDeployment::SelfHosted;
    assert!(register_pull_request_cache(&mut connection, &dep_mismatch).is_err());

    let mut cred_mismatch = base_registration.clone();
    cred_mismatch.credential_reference =
        CredentialReference::parse("keychain:github.com/different").unwrap();
    assert!(register_pull_request_cache(&mut connection, &cred_mismatch).is_err());

    let before_accounts = list_provider_accounts(&mut connection).unwrap();
    let initial_account_count = before_accounts.len();
    assert!(initial_account_count >= 1);

    connection
        .batch_execute(
            "CREATE TRIGGER fail_repo_insert BEFORE INSERT ON provider_repository
             BEGIN
                 SELECT RAISE(FAIL, 'induced repository insertion failure');
             END;",
        )
        .unwrap();

    let new_account_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitLab,
        deployment: StoredDeployment::SelfHosted,
        host: store::ProviderHost::parse("gitlab.corp.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "gitlab.corp.com"),
        remote_account_id: "corp-42".to_string(),
        credential_reference: CredentialReference::parse("keychain:gitlab.corp.com/token").unwrap(),
        login: Some(OTHER_LOGIN.to_string()),
        remote_repository_id: "corp-repo-99".to_string(),
        display_name: "corp/repo".to_string(),
        full_path: "corp/repo".to_string(),
    };

    let induced_err = register_pull_request_cache(&mut connection, &new_account_registration);
    assert!(induced_err.is_err());

    connection.batch_execute("DROP TRIGGER fail_repo_insert;").unwrap();

    let after_accounts = list_provider_accounts(&mut connection).unwrap();
    assert_eq!(after_accounts.len(), initial_account_count);
    assert!(!after_accounts.iter().any(|a| a.remote_account_id == "corp-42"));
}

#[test]
fn test_rebind_explicit_cas_and_retained_chain() {
    let dir = scratch();
    let mut connection = open_in(dir.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);

    let original_account = provider_account();
    let original_repo = provider_repository();
    let original_pr = pull_request(&head);
    let draft = review_draft(&head, ReviewDraftState::Drafting);
    store::save_review_draft(&mut connection, &draft, &[]).unwrap();
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    store::append_draft_comment(&mut connection, &comment).unwrap();

    let replacement_cred = CredentialReference::parse("keychain:github.com/rebound-token").unwrap();

    let mut stale_expected = original_account.clone();
    stale_expected.credential_reference =
        CredentialReference::parse("keychain:github.com/stale").unwrap();
    let stale_err =
        rebind_pull_request_cache_account(&mut connection, &stale_expected, &replacement_cred);
    assert!(stale_err.is_err());

    let mut wrong_host = original_account.clone();
    wrong_host.host =
        store::ProviderHost::parse("github.enterprise.com").expect("fixture provider host");
    assert!(
        rebind_pull_request_cache_account(&mut connection, &wrong_host, &replacement_cred).is_err()
    );

    let rebound =
        rebind_pull_request_cache_account(&mut connection, &original_account, &replacement_cred)
            .unwrap();
    assert_eq!(rebound.id, original_account.id);
    assert_eq!(rebound.credential_reference, replacement_cred);

    let fetched_account =
        store::find_provider_account(&mut connection, &original_account.id).unwrap().unwrap();
    assert_eq!(fetched_account.id, original_account.id);
    assert_eq!(fetched_account.credential_reference, replacement_cred);

    let fetched_repo =
        store::find_provider_repository(&mut connection, &original_repo.id).unwrap().unwrap();
    assert_eq!(fetched_repo.id, original_repo.id);
    assert_eq!(fetched_repo.provider_account_id, original_account.id);

    let fetched_pr = store::find_pull_request(&mut connection, &original_pr.id).unwrap().unwrap();
    assert_eq!(fetched_pr.id, original_pr.id);

    let fetched_draft = store::find_review_draft(&mut connection, &draft.id).unwrap().unwrap();
    assert_eq!(fetched_draft.id, draft.id);

    let comments = store::list_draft_comments(&mut connection, &draft.id).unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].comment.id, comment.id);

    let registration_after_rebind = PullRequestCacheRegistration {
        provider_kind: original_account.provider_kind,
        deployment: original_account.deployment,
        host: original_account.host.clone(),
        origin: original_account.origin.clone(),
        remote_account_id: original_account.remote_account_id.clone(),
        credential_reference: replacement_cred.clone(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: original_repo.remote_repository_id.clone(),
        display_name: original_repo.display_name.clone(),
        full_path: original_repo.full_path.clone(),
    };
    let post_rebind_result =
        register_pull_request_cache(&mut connection, &registration_after_rebind).unwrap();
    assert_eq!(post_rebind_result.account.id, original_account.id);
    assert_eq!(post_rebind_result.repository.id, original_repo.id);
}

#[test]
fn test_snapshot_empty_unknown_scope_pagination_and_revision_refusal() {
    let dir = scratch();
    let mut connection = open_in(dir.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);

    let valid_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };

    let unknown_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: RecordId::generate().expect("record id"),
    };
    let unknown_err = read_pull_request_cache(&mut connection, &unknown_scope, None);
    assert!(unknown_err.is_err());

    let empty_repo_id = RecordId::generate().expect("record id");
    let empty_repo = ProviderRepositoryRecord {
        id: empty_repo_id.clone(),
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        remote_repository_id: "empty-repo".to_string(),
        display_name: "empty/repo".to_string(),
        full_path: "empty/repo".to_string(),
    };
    store::upsert_provider_repository(&mut connection, &empty_repo).unwrap();

    let empty_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: empty_repo_id.clone(),
    };
    let empty_snapshot = read_pull_request_cache(&mut connection, &empty_scope, None).unwrap();
    assert_eq!(empty_snapshot.items.len(), 0);
    assert!(empty_snapshot.state.is_none());
    assert!(empty_snapshot.next_cursor.is_none());

    connection
        .batch_execute("DELETE FROM pull_request; DELETE FROM pull_request_sync_state;")
        .unwrap();

    let started_at = BASE_TIMESTAMP;
    let sync_state =
        store::begin_pull_request_refresh(&mut connection, &valid_scope, started_at).unwrap();
    assert_eq!(sync_state.generation, 1);
    assert_eq!(sync_state.revision, 0);

    let total_rows = 4001;
    let mut expected_rows = Vec::with_capacity(total_rows);
    use store::sql_schema::pull_request::dsl as pr_dsl;
    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for i in 1..=total_rows {
                let pr_id = RecordId::generate().expect("record id");
                let remote_id = format!("pr-{i}");
                let title = format!("Pull Request {i}");
                let provider_updated_at = if i <= 2500 {
                    Some(BASE_TIMESTAMP + 2)
                } else if i <= 3500 {
                    Some(BASE_TIMESTAMP + 1)
                } else {
                    None
                };
                expected_rows.push((provider_updated_at, pr_id.clone()));
                diesel::insert_into(pr_dsl::pull_request)
                    .values((
                        pr_dsl::id.eq(pr_id),
                        pr_dsl::provider_repository_id.eq(&valid_scope.provider_repository_id),
                        pr_dsl::remote_pull_request_id.eq(remote_id),
                        pr_dsl::number.eq(i as i32),
                        pr_dsl::title.eq(title),
                        pr_dsl::state.eq(PullRequestState::Open),
                        pr_dsl::head_oid.eq(head.clone()),
                        pr_dsl::fetched_at.eq(BASE_TIMESTAMP),
                        pr_dsl::provider_updated_at.eq(provider_updated_at),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
        .unwrap();
    expected_rows.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    let page1 = read_pull_request_cache(&mut connection, &valid_scope, None).unwrap();
    let expected_page1 = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit");
    assert_eq!(page1.items.len(), expected_page1);
    assert!(page1.next_cursor.is_some());
    let cursor = page1.next_cursor.unwrap();
    assert_eq!(cursor.observed_generation(), Some(1));
    assert_eq!(cursor.observed_revision(), Some(0));
    assert_eq!(cursor.last_provider_updated_at(), Some(BASE_TIMESTAMP + 2));
    assert_eq!(cursor.last_id(), &page1.items.last().expect("first page item").id);

    let page2 = read_pull_request_cache(&mut connection, &valid_scope, Some(&cursor)).unwrap();
    let expected_page2 = expected_page1;
    assert_eq!(page2.items.len(), expected_page2);
    let cursor2 = page2.next_cursor.unwrap();
    assert_eq!(cursor2.last_provider_updated_at(), None);
    assert_eq!(cursor2.last_id(), &page2.items.last().expect("second page item").id);

    let page3 = read_pull_request_cache(&mut connection, &valid_scope, Some(&cursor2)).unwrap();
    let expected_page3 = 1;
    assert_eq!(page3.items.len(), expected_page3);
    assert!(page3.next_cursor.is_none());

    let mut seen_ids = HashSet::with_capacity(total_rows);
    let actual_rows: Vec<_> =
        page1.items.into_iter().chain(page2.items).chain(page3.items).collect();
    assert_eq!(actual_rows.len(), total_rows);
    for (actual, expected) in actual_rows.iter().zip(&expected_rows) {
        assert_eq!(actual.provider_updated_at, expected.0);
        assert_eq!(actual.id, expected.1);
        assert!(seen_ids.insert(actual.id.clone()));
    }
    assert_eq!(seen_ids.len(), total_rows);

    let wrong_scope_cursor_err =
        read_pull_request_cache(&mut connection, &empty_scope, Some(&cursor));
    assert!(wrong_scope_cursor_err.is_err());

    store::begin_pull_request_refresh(&mut connection, &valid_scope, started_at + 100).unwrap();
    let changed_revision_err =
        read_pull_request_cache(&mut connection, &valid_scope, Some(&cursor));
    assert!(changed_revision_err.is_err());
}

#[test]
fn test_snapshot_rejects_cursor_after_upsert_moves_item_across_page_boundary() {
    let dir = scratch();
    let mut connection = open_in(dir.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    connection.batch_execute("DELETE FROM pull_request;").unwrap();

    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let expected_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    use store::sql_schema::pull_request::dsl as pr_dsl;
    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for index in 0..expected_rows {
                let number = i32::try_from(index + 1).expect("fixture number");
                diesel::insert_into(pr_dsl::pull_request)
                    .values((
                        pr_dsl::id.eq(RecordId::generate().expect("record id")),
                        pr_dsl::provider_repository_id.eq(&scope.provider_repository_id),
                        pr_dsl::remote_pull_request_id.eq(format!("pr-{number}")),
                        pr_dsl::number.eq(number),
                        pr_dsl::title.eq(format!("Pull Request {number}")),
                        pr_dsl::state.eq(PullRequestState::Open),
                        pr_dsl::head_oid.eq(head.clone()),
                        pr_dsl::fetched_at.eq(BASE_TIMESTAMP),
                        pr_dsl::provider_updated_at.eq(Some(BASE_TIMESTAMP)),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
        .unwrap();

    let actual_rows: i64 = pr_dsl::pull_request.count().get_result(&mut connection).unwrap();
    assert_eq!(actual_rows, i64::try_from(expected_rows).expect("fixture count"));
    assert!(actual_rows > 0);

    let unsynced_page1 = read_pull_request_cache(&mut connection, &scope, None).unwrap();
    assert_eq!(unsynced_page1.items.len(), expected_rows - 1);
    let unsynced_cursor = unsynced_page1.next_cursor.expect("next page cursor");
    let mut unsynced_moved = unsynced_page1.items.first().expect("first page item").clone();
    unsynced_moved.provider_updated_at = Some(BASE_TIMESTAMP - 1);
    store::upsert_pull_request(&mut connection, &unsynced_moved).unwrap();
    assert_domain_refusal(
        read_pull_request_cache(&mut connection, &scope, Some(&unsynced_cursor)),
        "cursor revision changed",
    );

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).unwrap();
    assert_eq!(started.revision, 0);

    let page1 = read_pull_request_cache(&mut connection, &scope, None).unwrap();
    assert_eq!(page1.items.len(), expected_rows - 1);
    let cursor = page1.next_cursor.expect("next page cursor");
    let mut moved = page1.items.first().expect("first page item").clone();
    moved.provider_updated_at = Some(BASE_TIMESTAMP - 2);
    store::upsert_pull_request(&mut connection, &moved).unwrap();

    let current =
        store::find_pull_request_sync_state(&mut connection, &scope).unwrap().expect("sync state");
    assert_eq!(current.revision, started.revision + 1);
    assert_domain_refusal(
        read_pull_request_cache(&mut connection, &scope, Some(&cursor)),
        "cursor revision changed",
    );
}

#[test]
fn test_unsynced_cache_revision_tracks_sort_key_writes_without_sync_state() {
    let dir = scratch();
    let mut connection = open_in(dir.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    connection.batch_execute("DELETE FROM pull_request;").unwrap();

    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let extra = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    let initial_revision = cache_revision(&mut connection, &scope.provider_repository_id);
    let mut first_id = None;
    use store::sql_schema::pull_request::dsl as pr_dsl;
    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for index in 0..extra {
                let id = RecordId::generate().expect("record id");
                if index == 0 {
                    first_id = Some(id.clone());
                }
                diesel::insert_into(pr_dsl::pull_request)
                    .values((
                        pr_dsl::id.eq(id),
                        pr_dsl::provider_repository_id.eq(&scope.provider_repository_id),
                        pr_dsl::remote_pull_request_id.eq(format!("pr-{index}")),
                        pr_dsl::number.eq(i32::try_from(index + 1).expect("fixture number")),
                        pr_dsl::title.eq("title"),
                        pr_dsl::state.eq(PullRequestState::Open),
                        pr_dsl::head_oid.eq(head.clone()),
                        pr_dsl::fetched_at.eq(BASE_TIMESTAMP),
                        pr_dsl::provider_updated_at.eq(Some(BASE_TIMESTAMP)),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
        .unwrap();
    let first_id = first_id.expect("fixture row");
    assert_eq!(
        cache_revision(&mut connection, &scope.provider_repository_id),
        initial_revision + i64::try_from(extra).expect("fixture count")
    );

    let first_page = read_pull_request_cache(&mut connection, &scope, None).unwrap();
    assert!(first_page.state.is_none());
    let cursor = first_page.next_cursor.expect("next page");
    let revision = cache_revision(&mut connection, &scope.provider_repository_id);
    diesel::update(pr_dsl::pull_request.find(&first_id))
        .set(pr_dsl::title.eq("renamed"))
        .execute(&mut connection)
        .unwrap();
    assert_eq!(cache_revision(&mut connection, &scope.provider_repository_id), revision);
    assert_eq!(
        read_pull_request_cache(&mut connection, &scope, Some(&cursor)).unwrap().items.len(),
        1
    );

    diesel::update(pr_dsl::pull_request.find(&first_id))
        .set(pr_dsl::provider_updated_at.eq(Some(BASE_TIMESTAMP + 1)))
        .execute(&mut connection)
        .unwrap();
    assert_eq!(cache_revision(&mut connection, &scope.provider_repository_id), revision + 1);
    assert_domain_refusal(
        read_pull_request_cache(&mut connection, &scope, Some(&cursor)),
        "cursor revision changed",
    );

    let fresh_cursor = read_pull_request_cache(&mut connection, &scope, None)
        .unwrap()
        .next_cursor
        .expect("fresh next page");
    diesel::delete(pr_dsl::pull_request.find(&first_id)).execute(&mut connection).unwrap();
    assert_eq!(cache_revision(&mut connection, &scope.provider_repository_id), revision + 2);
    assert_domain_refusal(
        read_pull_request_cache(&mut connection, &scope, Some(&fresh_cursor)),
        "cursor revision changed",
    );
}

#[test]
fn pull_request_cache_filters_state_before_applying_the_window() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    connection.batch_execute("DELETE FROM pull_request;").expect("clear seeded pull request");

    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let open_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    use store::sql_schema::pull_request::dsl as pr_dsl;
    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for index in 0..open_rows {
                diesel::insert_into(pr_dsl::pull_request)
                    .values((
                        pr_dsl::id.eq(RecordId::generate().expect("record id")),
                        pr_dsl::provider_repository_id.eq(&scope.provider_repository_id),
                        pr_dsl::remote_pull_request_id.eq(format!("open-{index}")),
                        pr_dsl::number.eq(i32::try_from(index + 1).expect("fixture number")),
                        pr_dsl::title.eq("open"),
                        pr_dsl::state.eq(PullRequestState::Open),
                        pr_dsl::head_oid.eq(head.clone()),
                        pr_dsl::fetched_at.eq(BASE_TIMESTAMP),
                        pr_dsl::provider_updated_at.eq(Some(
                            BASE_TIMESTAMP + i64::try_from(index + 1).expect("fixture timestamp"),
                        )),
                    ))
                    .execute(conn)?;
            }
            diesel::insert_into(pr_dsl::pull_request)
                .values((
                    pr_dsl::id.eq(RecordId::generate().expect("record id")),
                    pr_dsl::provider_repository_id.eq(&scope.provider_repository_id),
                    pr_dsl::remote_pull_request_id.eq("closed-match"),
                    pr_dsl::number.eq(i32::try_from(open_rows + 1).expect("fixture number")),
                    pr_dsl::title.eq("closed"),
                    pr_dsl::state.eq(PullRequestState::Closed),
                    pr_dsl::head_oid.eq(head.clone()),
                    pr_dsl::fetched_at.eq(BASE_TIMESTAMP),
                    pr_dsl::provider_updated_at.eq(Some(BASE_TIMESTAMP)),
                ))
                .execute(conn)?;
            Ok(())
        })
        .expect("seed pull requests");

    let population: i64 = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .count()
        .get_result(&mut connection)
        .expect("pull request population");
    assert!(population > PULL_REQUEST_LIST_LIMIT);
    let matching_population: i64 = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .filter(pr_dsl::state.eq(PullRequestState::Closed))
        .count()
        .get_result(&mut connection)
        .expect("matching pull request population");
    assert!(matching_population >= 1);

    let snapshot = read_pull_request_cache_filtered(
        &mut connection,
        &scope,
        Some(PullRequestState::Closed),
        None,
    )
    .expect("filtered pull request cache");
    assert_eq!(snapshot.items.len(), usize::try_from(matching_population).expect("match count"));
    assert_eq!(snapshot.items[0].number, i32::try_from(open_rows + 1).expect("fixture number"));
}

#[test]
fn test_snapshot_orders_provider_recency_with_id_ties_and_nulls() {
    let dir = scratch();
    let mut connection = open_in(dir.path());
    let head = seeded_oid("aa");
    seed_chain(&mut connection, &head);
    connection.batch_execute("DELETE FROM pull_request;").unwrap();

    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    };
    let timestamps = [
        Some(1),
        Some(3),
        Some(2),
        Some(3),
        None,
        Some(2),
        Some(1),
        Some(3),
        None,
        Some(2),
        Some(1),
        None,
    ];
    let expected_rows = [2, 4, 8, 3, 6, 10, 1, 7, 11, 5, 9, 12];
    let expected_seeded_rows = 12;
    assert_eq!(timestamps.len(), expected_seeded_rows);
    assert_eq!(expected_rows.len(), expected_seeded_rows);

    for (index, timestamp) in timestamps.iter().enumerate() {
        let number = i32::try_from(index + 1).expect("fixture number");
        let mut record = pull_request(&head);
        record.id = seeded_id(&format!("{:02x}", number));
        record.remote_pull_request_id = format!("pr-{number}");
        record.number = number;
        record.provider_updated_at = *timestamp;
        store::upsert_pull_request(&mut connection, &record).unwrap();
    }

    use store::sql_schema::pull_request::dsl as pr_dsl;
    let seeded_rows: i64 = pr_dsl::pull_request.count().get_result(&mut connection).unwrap();
    assert_eq!(seeded_rows, i64::try_from(expected_seeded_rows).expect("fixture count"));

    let snapshot = read_pull_request_cache(&mut connection, &scope, None).unwrap();
    assert_eq!(snapshot.items.len(), usize::try_from(seeded_rows).expect("fixture count"));
    assert!(snapshot.next_cursor.is_none());
    let actual_rows: Vec<_> = snapshot.items.iter().map(|record| record.number).collect();
    assert_eq!(actual_rows, expected_rows);
}

#[test]
fn test_targets_pagination_multi_scope_and_no_secrets() {
    let dir = scratch();
    let mut connection = open_in(dir.path());

    let empty_targets = list_pull_request_cache_targets(&mut connection, None).unwrap();
    assert_eq!(empty_targets.targets.len(), 0);
    assert!(empty_targets.next_cursor.is_none());

    let acct1_id = RecordId::generate().expect("record id");
    let acct1 = ProviderAccountRecord {
        id: acct1_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "user-alpha".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/secret1").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
    };
    store::upsert_provider_account(&mut connection, &acct1).unwrap();

    let acct2_id = RecordId::generate().expect("record id");
    let acct2 = ProviderAccountRecord {
        id: acct2_id.clone(),
        provider_kind: StoredProviderKind::GitLab,
        deployment: StoredDeployment::SelfHosted,
        host: store::ProviderHost::parse("gitlab.local").expect("fixture provider host"),
        origin: format!("https://{}:443", "gitlab.local"),
        remote_account_id: "user-beta".to_string(),
        credential_reference: CredentialReference::parse("keychain:gitlab.local/secret2").unwrap(),
        login: Some(OTHER_LOGIN.to_string()),
    };
    store::upsert_provider_account(&mut connection, &acct2).unwrap();

    let total_targets = 2001;
    use store::sql_schema::provider_repository::dsl as repo_dsl;
    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for i in 1..=total_targets {
                let owner_id = if i <= 1000 { &acct1_id } else { &acct2_id };
                let repo_id = RecordId::generate().expect("record id");
                let remote_id = format!("remote-repo-{i}");
                let display = format!("repo/item-{i}");
                let full_path = display.clone();
                diesel::insert_into(repo_dsl::provider_repository)
                    .values((
                        repo_dsl::id.eq(repo_id),
                        repo_dsl::provider_account_id.eq(owner_id),
                        repo_dsl::remote_repository_id.eq(remote_id),
                        repo_dsl::display_name.eq(display),
                        repo_dsl::full_path.eq(full_path),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
        .unwrap();

    let page1 = list_pull_request_cache_targets(&mut connection, None).unwrap();
    let expected_page1 = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT).expect("page limit");
    assert_eq!(page1.targets.len(), expected_page1);
    assert!(page1.next_cursor.is_some());

    let page2 =
        list_pull_request_cache_targets(&mut connection, page1.next_cursor.as_ref()).unwrap();
    let expected_page2 = 1;
    assert_eq!(page2.targets.len(), expected_page2);
    assert!(page2.next_cursor.is_none());

    let mut seen_ids = HashSet::with_capacity(total_targets);
    let mut previous_id = None;
    for target in page1.targets.iter().chain(page2.targets.iter()) {
        if let Some(prev) = previous_id {
            assert!(prev < target.provider_repository_id);
        }
        previous_id = Some(target.provider_repository_id.clone());
        assert!(seen_ids.insert(target.provider_repository_id.clone()));
    }
    assert_eq!(seen_ids.len(), total_targets);

    let sample = &page1.targets[0];
    assert!(!sample.host.as_str().is_empty());
    assert!(!sample.remote_account_id.is_empty());
    assert!(!sample.remote_repository_id.is_empty());
    assert!(!sample.display_name.is_empty());
}

#[tokio::test]
async fn test_async_sql_store_end_to_end() {
    let dir = scratch();
    let database_path = dir.path().join("store.db");
    let store = open_app_sql_store(&database_path).unwrap();

    let registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "async-user".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/async-init").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "async-repo-1".to_string(),
        display_name: "async/repo".to_string(),
        full_path: "async/repo".to_string(),
    };
    let registered = store.register_pull_request_cache(registration).await.unwrap();
    assert_eq!(registered.account.host.as_str(), "github.com");
    assert_eq!(registered.repository.display_name, "async/repo");

    let replacement_cred = CredentialReference::parse("keychain:github.com/async-rebound").unwrap();
    let rebound = store
        .rebind_pull_request_cache_account(registered.account.clone(), replacement_cred.clone())
        .await
        .unwrap();
    assert_eq!(rebound.id, registered.account.id);
    assert_eq!(rebound.credential_reference, replacement_cred);

    let scope = PullRequestSyncScope {
        provider_account_id: registered.account.id.clone(),
        provider_repository_id: registered.repository.id.clone(),
    };
    let snapshot = store.read_pull_request_cache(scope, None).await.unwrap();
    assert_eq!(snapshot.items.len(), 0);
    assert!(snapshot.state.is_none());
    assert!(snapshot.next_cursor.is_none());

    let targets = store.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert_eq!(targets.targets[0].provider_repository_id, registered.repository.id);
    assert!(targets.next_cursor.is_none());
}

fn assert_domain_refusal(outcome: Result<impl std::fmt::Debug, Error>, needle: &str) {
    match outcome {
        Ok(accepted) => panic!("the refusal was accepted: {accepted:?}"),
        Err(Error::Validation { reason }) => {
            assert!(reason.contains(needle), "refusal reason {reason} lacks {needle}")
        }
        Err(other) => panic!("the refusal produced the wrong variant: {other:?}"),
    }
}

// see NGG-344: the cache write goes through the typed upsert, so both natural
// keys refuse in the domain instead of surfacing a backend constraint.
#[test]
fn test_registration_refuses_a_full_path_owned_by_another_repository_of_the_account() {
    let dir = scratch();
    let mut connection = open_in(dir.path());

    let first_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "acct-full-path".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/full").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "repo-first".to_string(),
        display_name: "org/shared-path".to_string(),
        full_path: "org/shared-path".to_string(),
    };
    let registered = register_pull_request_cache(&mut connection, &first_registration).unwrap();
    assert_eq!(registered.repository.full_path, "org/shared-path");

    let mut colliding_registration = first_registration.clone();
    colliding_registration.remote_repository_id = "repo-second".to_string();
    assert_ne!(
        colliding_registration.remote_repository_id, first_registration.remote_repository_id,
        "the collision must come from full_path, not from the remote repository id"
    );
    assert_eq!(colliding_registration.full_path, first_registration.full_path);

    assert_domain_refusal(
        register_pull_request_cache(&mut connection, &colliding_registration),
        "full path",
    );

    let listing = list_provider_repositories(&mut connection, &registered.account.id).unwrap();
    assert!(!listing.has_more);
    let expected_repos = 1;
    assert_eq!(listing.repositories.len(), expected_repos, "repos: {:?}", listing.repositories);
    assert_eq!(listing.repositories[0].id, registered.repository.id);
    assert_eq!(listing.repositories[0].remote_repository_id, "repo-first");
}
