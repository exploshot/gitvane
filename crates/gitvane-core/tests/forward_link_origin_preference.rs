use gitvane_core::repository_provider_links::resolve_remote_forward_link;
use shared_types::{ForwardRepositoryLinkResolution, RemoteEntry};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind,
};

const HOST: &str = "git.example.test";
const CANONICAL_ORIGIN: &str = "https://git.example.test:443";
const ORIGIN_URL: &str = "https://git.example.test/group/primary.git";
const OTHER_URL: &str = "https://git.example.test/group/secondary.git";
const PRIMARY_PATH: &str = "group/primary";
const SECONDARY_PATH: &str = "group/secondary";
const ORIGIN_NAME: &str = "origin";
const UPSTREAM_NAME: &str = "upstream";
const FORK_NAME: &str = "fork";
const EXPECTED_ACCOUNTS: usize = 2;

fn remote(name: &str, url: &str) -> RemoteEntry {
    RemoteEntry { name: name.to_owned(), sanitized_url: url.to_owned() }
}

async fn account(sql: &store::SqlStore, number: usize) -> RecordId {
    let record = ProviderAccountRecord {
        id: RecordId::generate().expect("account id"),
        provider_kind: StoredProviderKind::GitLab,
        deployment: StoredDeployment::SelfHosted,
        host: ProviderHost::parse(HOST).expect("host"),
        origin: CANONICAL_ORIGIN.to_owned(),
        remote_account_id: number.to_string(),
        credential_reference: CredentialReference::parse(&format!("keychain:{HOST}/{number}"))
            .expect("credential"),
        login: Some(format!("user-{number}")),
    };
    let id = record.id.clone();
    sql.upsert_provider_account(record).await.expect("account stored");
    id
}

async fn cache(sql: &store::SqlStore, account: &RecordId, full_path: &str) {
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: RecordId::generate().expect("repository id"),
        provider_account_id: account.clone(),
        remote_repository_id: format!("{account:?}-{full_path}"),
        display_name: full_path.to_owned(),
        full_path: full_path.to_owned(),
    })
    .await
    .expect("repository cached");
}

async fn fixture() -> (tempfile::TempDir, store::SqlStore, Vec<RecordId>) {
    let root = tempfile::tempdir().expect("root");
    let sql = store::open_app_sql_store(root.path()).expect("store");
    let first = account(&sql, 1).await;
    let second = account(&sql, 2).await;
    (root, sql, vec![first, second])
}

fn candidate_paths(resolution: &ForwardRepositoryLinkResolution) -> Vec<String> {
    match resolution {
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            candidates.iter().map(|candidate| candidate.full_path.clone()).collect()
        }
        _ => Vec::new(),
    }
}

#[tokio::test]
async fn the_origin_remote_wins_between_two_visible_cached_candidates() {
    let (_root, sql, accounts) = fixture().await;
    assert_eq!(accounts.len(), EXPECTED_ACCOUNTS);
    cache(&sql, &accounts[0], PRIMARY_PATH).await;
    cache(&sql, &accounts[0], SECONDARY_PATH).await;

    let outcome = resolve_remote_forward_link(
        &sql,
        &[remote(UPSTREAM_NAME, OTHER_URL), remote(ORIGIN_NAME, ORIGIN_URL)],
    )
    .await
    .expect("resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.full_path, PRIMARY_PATH);
        }
        other => panic!("expected the origin candidate, got {other:?}"),
    }
}

#[tokio::test]
async fn two_cached_candidates_stay_ambiguous_when_no_remote_is_origin() {
    let (_root, sql, accounts) = fixture().await;
    cache(&sql, &accounts[0], PRIMARY_PATH).await;
    cache(&sql, &accounts[0], SECONDARY_PATH).await;

    let outcome = resolve_remote_forward_link(
        &sql,
        &[remote(UPSTREAM_NAME, OTHER_URL), remote(FORK_NAME, ORIGIN_URL)],
    )
    .await
    .expect("resolution");

    let paths = candidate_paths(&outcome.resolution);
    assert_eq!(paths.len(), 2, "{:?}", outcome.resolution);
    assert!(paths.contains(&PRIMARY_PATH.to_owned()));
    assert!(paths.contains(&SECONDARY_PATH.to_owned()));
}

#[tokio::test]
async fn two_cached_candidates_stay_ambiguous_when_origin_matches_both() {
    let (_root, sql, accounts) = fixture().await;
    cache(&sql, &accounts[0], PRIMARY_PATH).await;
    cache(&sql, &accounts[1], PRIMARY_PATH).await;

    let outcome = resolve_remote_forward_link(&sql, &[remote(ORIGIN_NAME, ORIGIN_URL)])
        .await
        .expect("resolution");

    let paths = candidate_paths(&outcome.resolution);
    assert_eq!(paths, vec![PRIMARY_PATH.to_owned(), PRIMARY_PATH.to_owned()]);
}
