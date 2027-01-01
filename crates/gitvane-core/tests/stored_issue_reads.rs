use crate::provider_service_support;
use crate::record_seed::SeedStore;

use std::sync::Arc;

use gitvane_core::issue_intake::{cached_provider_issue_page, refresh_provider_issue_page};
use gitvane_core::provider_adapter::SystemProviderTransportFactory;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_service::ProviderService;
use gitvane_core::repository_pull_requests::live_or_stored_link;
use gitvane_core::stored_reads::{self, StoredItem};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderIssuePage, ProviderIssueState, ProviderKind,
    ProviderProfile, ProviderRepository, ProviderTokenKind,
};
use store::issue_cache::{self, CacheKey, Stored};

const CONNECTION: &str = "github|https://api.github.com:443|1";

struct SignInExpired;

struct LockedCredentials;

impl ApiCredentialStore for LockedCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Denied })
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

fn answered(status: StatusCode, value: &Value) -> HttpResponse {
    let body = serde_json::to_vec(value).unwrap();
    HttpResponse { status, headers: HeaderMap::new(), body }
}

impl HttpTransport for SignInExpired {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            if request.url().path().ends_with("/user") {
                return Ok(answered(StatusCode::OK, &json!({"id":1,"login":"reader"})));
            }
            Ok(answered(StatusCode::UNAUTHORIZED, &json!({"message":"Bad credentials"})))
        })
    }
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "reader".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: CONNECTION.to_owned(),
        remote_id: "42".to_owned(),
        full_path: "group/project".to_owned(),
        web_url: "https://github.com/group/project".to_owned(),
        can_write: false,
    }
}

async fn restored_with_cache(
    directory: &tempfile::TempDir,
) -> (Arc<store::SqlStore>, ProviderService) {
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let (cache, _) = store::open_cache_store(directory.path(), &store::CacheInstance::gui())
        .expect("cache store");
    sql.attach_issue_cache(Arc::new(cache)).expect("issue cache");
    let service = provider_service_support::restored(
        Arc::clone(&sql),
        &profile(),
        Arc::new(SignInExpired),
        SpendCaller::ManualRefresh,
    )
    .await;
    (sql, service)
}

fn locked_service(sql: &Arc<store::SqlStore>) -> ProviderService {
    ProviderService::with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        Arc::new(LockedCredentials),
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemProviderTransportFactory),
        SpendCaller::ManualRefresh,
    )
    .expect("locked service")
}

#[tokio::test]
async fn copies_of_an_account_that_is_gone_are_deleted() {
    let directory = tempfile::tempdir().expect("data directory");
    let (sql, service) = restored_with_cache(&directory).await;
    let account = service.connected_account_id(CONNECTION).await.expect("account");
    let copy = Stored { fetched_at_millis: 1, value: 7_u64 };
    for owner in [account.as_str(), "gone"] {
        issue_cache::save_read(&sql, owner, "42", "item", &copy).await.expect("stored copy");
    }

    service.forget_removed_copies().await.expect("sweep");

    let kept = issue_cache::load_read::<u64>(&sql, &account, "42", "item").await.expect("kept");
    assert!(kept.is_some());
    let gone = issue_cache::load_read::<u64>(&sql, "gone", "42", "item").await.expect("gone");
    assert!(gone.is_none());
}

#[tokio::test]
async fn an_expired_sign_in_keeps_the_stored_issue_list() {
    let directory = tempfile::tempdir().expect("data directory");
    let (sql, service) = restored_with_cache(&directory).await;
    let account = service.connected_account_id(CONNECTION).await.expect("account");
    let key = CacheKey::Forge {
        account,
        remote_id: "42".to_owned(),
        state: ProviderIssueState::Open,
        cursor: None,
    };
    let page = ProviderIssuePage { items: Vec::new(), records: Vec::new(), next_cursor: None };
    issue_cache::save(&sql, &key, &page).await.expect("stored page");
    let environment = ProviderEnvironment::with_provider(Arc::clone(&sql), Arc::new(service));

    refresh_provider_issue_page(&environment, repository(), None, ProviderIssueState::Open)
        .await
        .expect_err("an expired sign-in");

    let kept = issue_cache::load::<ProviderIssuePage>(&sql, &key).await.expect("cache read");
    assert!(kept.is_some());
}

#[tokio::test]
async fn a_locked_keychain_reads_the_stored_copy_until_the_account_is_removed() {
    let directory = tempfile::tempdir().expect("data directory");
    let (sql, service) = restored_with_cache(&directory).await;
    let item = StoredItem::Issue(7);
    stored_reads::keep(&sql, &service, &repository(), &item, 7_u64).await.expect("stored copy");
    let locked = locked_service(&sql);

    let shown = stored_reads::load::<u64>(&sql, &locked, &repository(), &item).await.expect("read");
    assert_eq!(shown.map(|copy| copy.value), Some(7));

    store::remove_provider_profile(&sql, CONNECTION).expect("account removed");
    let gone = stored_reads::load::<u64>(&sql, &locked, &repository(), &item).await.expect("read");
    assert!(gone.is_none());
}

#[tokio::test]
async fn a_locked_keychain_still_shows_the_stored_issue_list_of_a_checkout() {
    let directory = tempfile::tempdir().expect("data directory");
    let (sql, service) = restored_with_cache(&directory).await;
    let account = service.connected_account_id(CONNECTION).await.expect("account");
    let repository = repository();
    sql.seed_provider_repository(store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("repository id"),
        provider_account_id: store::RecordId::parse(&account).expect("account id"),
        remote_repository_id: repository.remote_id.clone(),
        display_name: repository.full_path.clone(),
        full_path: repository.full_path.clone(),
    })
    .await
    .expect("repository stored");
    let key = CacheKey::Forge {
        account,
        remote_id: repository.remote_id.clone(),
        state: ProviderIssueState::Open,
        cursor: None,
    };
    let page = ProviderIssuePage { items: Vec::new(), records: Vec::new(), next_cursor: None };
    issue_cache::save(&sql, &key, &page).await.expect("stored page");
    let checkout = directory.path().join("checkout");
    git2::Repository::init(&checkout)
        .expect("checkout")
        .remote("origin", "https://github.com/group/project.git")
        .expect("remote");
    let environment =
        ProviderEnvironment::with_provider(Arc::clone(&sql), Arc::new(locked_service(&sql)));

    let page =
        cached_provider_issue_page(&environment, checkout.clone(), None, ProviderIssueState::Open)
            .await
            .expect("stored read");
    let link = live_or_stored_link(&environment, checkout.into()).await.expect("stored link");

    let listed = page.map(|(shown, ..)| shown.full_path);
    let linked = link.filter(|link| !link.live).map(|link| link.repository.full_path);
    assert_eq!((listed, linked), (Some(repository.full_path.clone()), Some(repository.full_path)));
}
