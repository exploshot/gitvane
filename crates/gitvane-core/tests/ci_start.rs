use crate::provider_service_support;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use gitvane_core::ci_runs::open_ci_session;
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{Method, Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderRepository,
    ProviderTokenKind,
};

const CONNECTION: &str = "github|https://api.github.com:443|1";
const WEB_URL: &str = "https://github.com/group/project";
const GITLAB_CONNECTION: &str = "gitlab|https://gitlab.com:443/api/v4|1";
const GITLAB_WEB_URL: &str = "https://gitlab.com/group/project";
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

struct GitLabRefusingStarts;

impl HttpTransport for GitLabRefusingStarts {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            if request.method() == Method::POST {
                assert!(path.ends_with("/pipeline"), "{path}");
                return answered(StatusCode::FORBIDDEN, json!({"message":"403 Forbidden"}));
            }
            if path.ends_with("/user") {
                return answered(StatusCode::OK, json!({"id":1,"username":"starter"}));
            }
            if path.ends_with("/personal_access_tokens/self") {
                return answered(StatusCode::OK, json!({"id":1,"active":true,"scopes":["api"]}));
            }
            if path.ends_with("/repository/commits") {
                return answered(StatusCode::OK, json!([{"id":LOADED_COMMIT}]));
            }
            if path.ends_with("/raw") {
                return Ok(HttpResponse {
                    status: StatusCode::OK,
                    headers: HeaderMap::new(),
                    body: b"build:\n  script: make\n".to_vec(),
                });
            }
            assert!(path.contains("/projects/"), "{path}");
            answered(
                StatusCode::OK,
                json!({"id":42,"path_with_namespace":"group/project","default_branch":"main",
                    "web_url":GITLAB_WEB_URL,
                    "permissions":{"project_access":{"access_level":40}}}),
            )
        })
    }
}

#[tokio::test]
async fn a_gitlab_start_answered_with_403_is_a_missing_permission() {
    let mut profile = profile();
    profile.account.connection_id = GITLAB_CONNECTION.to_owned();
    profile.account.kind = ProviderKind::GitLab;
    profile.account.api_origin = "https://gitlab.com:443/api/v4".to_owned();
    profile.account.web_origin = "https://gitlab.com:443".to_owned();
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let service = provider_service_support::restored(
        sql,
        &profile,
        Arc::new(GitLabRefusingStarts),
        SpendCaller::ManualRefresh,
    )
    .await;
    let linked = ProviderRepository {
        connection_id: GITLAB_CONNECTION.to_owned(),
        remote_id: "42".to_owned(),
        full_path: "group/project".to_owned(),
        web_url: GITLAB_WEB_URL.to_owned(),
        can_write: true,
    };
    let session = open_ci_session(&service, &linked).await.expect("CI session");
    let refused = session
        .start(".gitlab-ci.yml", "main", Some(LOADED_COMMIT), &BTreeMap::new())
        .await
        .expect_err("a forbidden start");
    assert!(
        matches!(&refused, Error::Dispatch { source, .. }
            if matches!(**source, Error::ProviderPermissionDenied { .. })),
        "{refused:?}"
    );
}
