use providers::subscription_auth::prepare_guest_subscription_credential;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::{AgentRunError, Error};
use shared_types::account_registry::AccountToolKind;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const EXPIRED_ACCESS: &str = "e30.eyJleHAiOjk0NjY4NDgwMCwiaHR0cHM6Ly9hcGkub3BlbmFpLmNvbS9hdXRoIjp7ImNoYXRncHRfYWNjb3VudF9pZCI6ImZpeHR1cmUtYWNjb3VudCJ9fQ.c2ln";
const FRESH_ACCESS: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDAsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJmaXh0dXJlLWFjY291bnQifX0.c2ln";
const OLD_REFRESH: &str = "fixture-old-refresh";
const NEW_REFRESH: &str = "fixture-new-refresh";
const PRIVATE_FILE_MODE: u32 = 0o600;

struct RefreshTransport {
    response: HttpResponse,
    requests: Mutex<Vec<Request>>,
}

impl HttpTransport for RefreshTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.requests.lock().expect("requests").push(request);
        let response = self.response.clone();
        Box::pin(async move { Ok(response) })
    }
}

fn transport(status: StatusCode, body: Value) -> (Arc<dyn HttpTransport>, Arc<RefreshTransport>) {
    let transport = Arc::new(RefreshTransport {
        response: HttpResponse {
            status,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&body).expect("response"),
        },
        requests: Mutex::new(Vec::new()),
    });
    (transport.clone(), transport)
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Vec<u8>) {
    let root = tempfile::tempdir().expect("root");
    let profile_root = root.path().canonicalize().expect("canonical root");
    let directory = profile_root.join("account");
    std::fs::create_dir(&directory).expect("profile");
    let original = serde_json::to_vec(&json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "id_token": FRESH_ACCESS,
            "access_token": EXPIRED_ACCESS,
            "refresh_token": OLD_REFRESH,
            "account_id": "fixture-account"
        },
        "last_refresh": "2026-10-12T00:00:00Z"
    }))
    .expect("credential");
    std::fs::write(directory.join("auth.json"), &original).expect("original credential");
    (root, profile_root, directory, original)
}

#[tokio::test]
async fn expired_codex_profile_refreshes_on_host_before_guest_staging() {
    let (_root, profile_root, directory, original) = fixture();
    let (network, mock) = transport(
        StatusCode::OK,
        json!({ "access_token": FRESH_ACCESS, "refresh_token": NEW_REFRESH }),
    );
    let guest = prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await
    .expect("refreshed guest credential");
    let disk = std::fs::read(directory.join("auth.json")).expect("stored credential");
    let guest: Value = serde_json::from_slice(&guest).expect("guest JSON");
    let disk: Value = serde_json::from_slice(&disk).expect("stored JSON");
    assert_eq!(guest["tokens"]["access_token"], FRESH_ACCESS);
    assert_eq!(guest["tokens"]["refresh_token"], "");
    assert_eq!(disk["tokens"]["access_token"], FRESH_ACCESS);
    assert_eq!(disk["tokens"]["refresh_token"], NEW_REFRESH);
    assert_ne!(serde_json::to_vec(&disk).expect("disk JSON"), original);
    assert_eq!(
        std::fs::metadata(directory.join("auth.json")).expect("metadata").permissions().mode()
            & 0o777,
        PRIVATE_FILE_MODE
    );
    let requests = mock.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url().as_str(), "https://auth.openai.com/oauth/token");
    let request: Value = serde_json::from_slice(
        requests[0].body().expect("request body").as_bytes().expect("request bytes"),
    )
    .expect("request JSON");
    assert_eq!(request["refresh_token"], OLD_REFRESH);
    assert_eq!(request["refresh_reason"], "proactive_expiry");
}

#[tokio::test]
async fn near_expiry_codex_profile_refreshes_before_staging() {
    let (_root, profile_root, directory, original) = fixture();
    let expiration = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs() + 60;
    let claims = json!({
        "exp": expiration,
        "https://api.openai.com/auth": { "chatgpt_account_id": "fixture-account" }
    });
    let token = format!(
        "e30.{}.c2ln",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("claims"))
    );
    let mut credential: Value = serde_json::from_slice(&original).expect("credential");
    credential["tokens"]["access_token"] = Value::String(token);
    std::fs::write(
        directory.join("auth.json"),
        serde_json::to_vec(&credential).expect("credential JSON"),
    )
    .expect("near expiry credential");
    let (network, mock) = transport(
        StatusCode::OK,
        json!({ "access_token": FRESH_ACCESS, "refresh_token": NEW_REFRESH }),
    );
    let guest = prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await
    .expect("refreshed guest credential");
    let guest: Value = serde_json::from_slice(&guest).expect("guest JSON");
    assert_eq!(guest["tokens"]["access_token"], FRESH_ACCESS);
    assert_eq!(mock.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn failed_codex_refresh_refuses_guest_staging_with_typed_relogin_reason() {
    let (_root, profile_root, directory, original) = fixture();
    let (network, mock) = transport(StatusCode::UNAUTHORIZED, json!({ "error": "invalid_grant" }));
    let outcome = prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await;
    assert!(matches!(
        outcome,
        Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
    ));
    assert_eq!(std::fs::read(directory.join("auth.json")).expect("stored credential"), original);
    assert_eq!(mock.requests.lock().expect("requests").len(), 1);
}
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
