mod provider_service_support;

use std::sync::Arc;

use gitvane_core::issue_intake::refresh_provider_issue_page;
use gitvane_core::provider_environment::ProviderEnvironment;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderIssuePage, ProviderIssueState, ProviderKind,
    ProviderProfile, ProviderRepository, ProviderTokenKind,
};
use store::issue_cache::{self, CacheKey};

const CONNECTION: &str = "github|https://api.github.com:443|1";

struct SignInExpired;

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

#[tokio::test]
async fn an_expired_sign_in_keeps_the_stored_issue_list() {
    let directory = tempfile::tempdir().expect("data directory");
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
    let repository = ProviderRepository {
        connection_id: CONNECTION.to_owned(),
        remote_id: "42".to_owned(),
        full_path: "group/project".to_owned(),
        web_url: "https://github.com/group/project".to_owned(),
        can_write: false,
    };

    refresh_provider_issue_page(&environment, repository, None, ProviderIssueState::Open)
        .await
        .expect_err("an expired sign-in");

    let kept = issue_cache::load::<ProviderIssuePage>(&sql, &key).await.expect("cache read");
    assert!(kept.is_some());
}
