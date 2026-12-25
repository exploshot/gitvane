mod provider_service_support;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use gitvane_core::ci_runs::open_ci_session;
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderRepository,
    ProviderTokenKind,
};

const CONNECTION: &str = "github|https://api.github.com:443|1";
const WEB_URL: &str = "https://github.com/group/project";
const LOADED_COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED_COMMIT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Scripted(Mutex<VecDeque<TransportResult>>);

impl HttpTransport for Scripted {
    fn send(&self, _: Request) -> ResponseFuture<'_> {
        Box::pin(async move { self.0.lock().unwrap().pop_front().expect("unexpected request") })
    }
}

fn answered(status: StatusCode, value: Value) -> TransportResult {
    let body = serde_json::to_vec(&value).unwrap();
    Ok(HttpResponse { status, headers: HeaderMap::new(), body })
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "starter".to_owned(),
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
async fn a_start_is_refused_when_the_branch_moved() {
    let repository = json!({"id":42,"full_name":"group/project","fork":false,
        "default_branch":"main","permissions":{"pull":true,"push":true,"admin":false},
        "html_url":WEB_URL});
    let absent = || answered(StatusCode::NOT_FOUND, json!({}));
    let account = json!({"id":1,"login":"starter"});
    let transport = Arc::new(Scripted(Mutex::new(VecDeque::from([
        answered(StatusCode::OK, account),
        answered(StatusCode::OK, repository.clone()),
        answered(StatusCode::OK, repository),
        answered(StatusCode::OK, json!([{"sha":MOVED_COMMIT}])),
        absent(),
    ]))));
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let service = provider_service_support::restored(
        sql,
        &profile(),
        transport.clone(),
        SpendCaller::ManualRefresh,
    )
    .await;
    let linked = ProviderRepository {
        connection_id: CONNECTION.to_owned(),
        remote_id: "42".to_owned(),
        full_path: "group/project".to_owned(),
        web_url: WEB_URL.to_owned(),
        can_write: true,
    };
    let session = open_ci_session(&service, &linked).await.expect("CI session");
    let refused = session
        .start("ci.yml", "main", Some(LOADED_COMMIT), &BTreeMap::new())
        .await
        .expect_err("a moved branch");
    assert!(
        matches!(&refused, Error::Validation { reason } if reason.contains("moved")),
        "{refused:?}"
    );
    assert!(transport.0.lock().unwrap().is_empty());
}
