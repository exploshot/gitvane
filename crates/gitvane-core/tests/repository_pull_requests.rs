use gitvane_core::pull_requests::process_cache_snapshot;
use gitvane_core::repository_pull_requests::{LinkPlan, plan_link};
use shared_types::pr_query::PrQueryState;
use shared_types::{ForwardRepositoryLinkResolution, LinkedProviderRepository};
use store::{
    CommitOid, PullRequestCacheSnapshot, PullRequestRecord, PullRequestState, PullRequestSyncScope,
    RecordId,
};

const ACCOUNT: &str = "account";
const HOST: &str = "example.test";
const FIRST_PATH: &str = "octo/widgets";
const REMOTE_ID: &str = "remote";
const HEAD_OID: &str = "1111111111111111111111111111111111111111";
const PAGE_LIMIT: u32 = 2;

fn repository(full_path: &str) -> LinkedProviderRepository {
    LinkedProviderRepository {
        provider_account_id: ACCOUNT.to_owned(),
        host: HOST.to_owned(),
        full_path: full_path.to_owned(),
    }
}

#[test]
fn linked_resolutions_connect_with_their_remote_id() {
    let cases = [
        (ForwardRepositoryLinkResolution::Resolved { repository: repository(FIRST_PATH) }, None),
        (
            ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere {
                repository: repository(FIRST_PATH),
            },
            None,
        ),
        (
            ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked {
                repository: repository(FIRST_PATH),
            },
            None,
        ),
        (
            ForwardRepositoryLinkResolution::Unverified {
                repository: repository(FIRST_PATH),
                linked_remote_id: Some(REMOTE_ID.to_owned()),
            },
            Some(REMOTE_ID.to_owned()),
        ),
    ];
    let population = cases.len();
    let mut checked = 0;
    for (resolution, linked_remote_id) in cases {
        assert_eq!(
            plan_link(resolution),
            LinkPlan::Connect { repository: repository(FIRST_PATH), linked_remote_id }
        );
        checked += 1;
    }
    assert!(population > 0);
    assert_eq!(checked, population);
}

fn cached(number: i32, state: PullRequestState, repository: &RecordId) -> PullRequestRecord {
    PullRequestRecord {
        id: RecordId::generate().expect("pull request id"),
        provider_repository_id: repository.clone(),
        remote_pull_request_id: format!("request-{number}"),
        number,
        title: format!("Pull request {number}"),
        state,
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        fetched_at: 0,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    }
}

fn first_open_page_has_more(states: &[PullRequestState]) -> bool {
    let repository = RecordId::generate().expect("repository id");
    let items = (1..).zip(states).map(|(number, state)| cached(number, *state, &repository));
    let snapshot = PullRequestCacheSnapshot {
        items: items.collect(),
        scope: PullRequestSyncScope {
            provider_account_id: RecordId::generate().expect("account id"),
            provider_repository_id: repository.clone(),
        },
        state: None,
        next_cursor: None,
        needs_fact_refresh: false,
    };
    let open = Some(PrQueryState::Open);
    let page = process_cache_snapshot(snapshot, open, 0, PAGE_LIMIT, 0, ACCOUNT.to_owned())
        .expect("first page");
    assert_eq!(page.items.len(), PAGE_LIMIT as usize);
    page.has_more
}

#[test]
fn a_full_page_offers_more_only_when_another_matching_pull_request_is_cached() {
    let (open, merged) = (PullRequestState::Open, PullRequestState::Merged);
    assert!(!first_open_page_has_more(&[open, open, merged]));
    assert!(first_open_page_has_more(&[open, open, merged, open]));
}

#[tokio::test]
async fn forge_listing_reports_broken_local_config_and_keeps_healthy_clone_matches() {
    use gitvane_core::forge_repositories::{ForgeRepositorySource, list_forge_repositories};
    use gitvane_core::provider_commands::ProviderFuture;
    use providers::contract::dto::{
        ForgeRepositoryListing, ForgeRepositorySummary, RepositoryPermissions, RepositorySummary,
    };
    use providers::contract::identity::RemoteRepositoryId;
    use shared_types::forge_repository::{
        ForgeRepositoryPage, ForgeRepositoryQuery, ForgeVisibility,
    };

    const REMOTE_URL: &str = "https://github.com/team/project.git";

    struct Source;
    impl ForgeRepositorySource for Source {
        fn list_forge_repositories<'a>(
            &'a self,
            _: &'a str,
            _: &'a ForgeRepositoryQuery,
        ) -> ProviderFuture<'a, ForgeRepositoryListing> {
            Box::pin(async {
                Ok(ForgeRepositoryListing {
                    items: vec![ForgeRepositorySummary {
                        summary: RepositorySummary {
                            remote_id: RemoteRepositoryId::from_number(1),
                            full_path: "team/project".to_owned(),
                            default_branch: None,
                            is_fork: false,
                            upstream: None,
                            upstream_full_path: None,
                            permissions: RepositoryPermissions::default(),
                            web_url: "https://github.com/team/project".to_owned(),
                        },
                        visibility: ForgeVisibility::Public,
                        stars: 0,
                        pushed_at: None,
                    }],
                    has_more: true,
                })
            })
        }
    }

    let directory = tempfile::tempdir().expect("temporary repositories");
    let healthy = directory.path().join("healthy");
    let broken = directory.path().join("broken");
    let repository = git2::Repository::init(&healthy).expect("healthy repository");
    repository.remote("origin", REMOTE_URL).expect("healthy remote");
    drop(repository);
    drop(git2::Repository::init(&broken).expect("repository before breaking config"));
    std::fs::write(broken.join(".git/config"), "[broken\n").expect("broken config written");
    let healthy = healthy.to_str().expect("healthy path").to_owned();
    let broken = broken.to_str().expect("broken path").to_owned();
    let reason = git_engine::list_remotes(&broken).expect_err("config cannot be read").to_string();
    let page = list_forge_repositories(
        &Source,
        "account",
        ForgeRepositoryQuery::new(None, None, 1).expect("query"),
        vec![broken.clone(), healthy.clone()],
    )
    .await
    .expect("partial listing");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].cloned_at.as_deref(), Some(healthy.as_str()));
    assert_eq!(page.unavailable_local_repositories.len(), 1);
    assert_eq!(page.unavailable_local_repositories[0].path, broken);
    assert_eq!(page.unavailable_local_repositories[0].reason, reason);
    assert!(page.has_more);
    let mut json = serde_json::to_value(&page).expect("page JSON");
    assert_eq!(
        serde_json::from_value::<ForgeRepositoryPage>(json.clone()).expect("round trip"),
        page
    );
    json.as_object_mut()
        .expect("page object")
        .remove("unavailableLocalRepositories")
        .expect("new field");
    let older = serde_json::from_value::<ForgeRepositoryPage>(json).expect("older peer page");
    assert_eq!(older.items.len(), page.items.len());
    assert!(older.unavailable_local_repositories.is_empty());
}
