use agents::{lock_codex_credential, read_selected_cli_credential};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use providers::subscription_auth::{
    begin_guest_codex_refresh, prepare_guest_subscription_credential, settle_guest_codex_refresh,
};
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, TransportFault, TransportResult,
    diagnostics::ConnectionFailure,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::{AgentRunError, Error};
use shared_types::account_registry::AccountToolKind;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

const EXPIRED_ACCESS: &str = "e30.eyJleHAiOjk0NjY4NDgwMCwiaHR0cHM6Ly9hcGkub3BlbmFpLmNvbS9hdXRoIjp7ImNoYXRncHRfYWNjb3VudF9pZCI6ImZpeHR1cmUtYWNjb3VudCJ9fQ.c2ln";
const FRESH_ACCESS: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDAsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJmaXh0dXJlLWFjY291bnQifX0.c2ln";
const EXPIRED_ACCESS_WITHOUT_ACCOUNT: &str = "e30.eyJleHAiOjk0NjY4NDgwMH0.c2ln";
const OLD_REFRESH: &str = "fixture-old-refresh";
const NEW_REFRESH: &str = "fixture-new-refresh";
const MANAGED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const PRIVATE_FILE_MODE: u32 = 0o600;
const LOCK_HOLD: Duration = Duration::from_millis(300);
const SETTLE_WAIT: Duration = Duration::from_secs(5);

struct RefreshTransport {
    response: HttpResponse,
    requests: Mutex<Vec<Request>>,
    on_send: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl HttpTransport for RefreshTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.requests.lock().expect("requests").push(request);
        let on_send = self.on_send.lock().expect("on_send").take();
        let response = self.response.clone();
        Box::pin(async move {
            if let Some(on_send) = on_send {
                on_send();
            }
            Ok(response)
        })
    }
}

fn transport(status: StatusCode, body: Value) -> (Arc<dyn HttpTransport>, Arc<RefreshTransport>) {
    let transport = Arc::new(RefreshTransport {
        response: reply(status, &body),
        requests: Mutex::new(Vec::new()),
        on_send: Mutex::new(None),
    });
    (transport.clone(), transport)
}

struct HeldTransport {
    reply: Mutex<Option<TransportResult>>,
    entered: Notify,
    release: Notify,
}

impl HttpTransport for HeldTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            self.reply.lock().expect("reply").take().expect("one request")
        })
    }
}

fn held_transport(reply: TransportResult) -> Arc<HeldTransport> {
    Arc::new(HeldTransport {
        reply: Mutex::new(Some(reply)),
        entered: Notify::new(),
        release: Notify::new(),
    })
}

fn reply(status: StatusCode, body: &Value) -> HttpResponse {
    HttpResponse {
        status,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(body).expect("response"),
    }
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
async fn expired_codex_profile_refreshes_managed_copy_before_guest_staging() {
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
    let disk = read_selected_cli_credential(AccountToolKind::Codex, &profile_root, &directory)
        .expect("stored credential");
    let guest: Value = serde_json::from_slice(&guest).expect("guest JSON");
    let disk: Value = serde_json::from_slice(&disk).expect("stored JSON");
    assert_eq!(guest["tokens"]["access_token"], FRESH_ACCESS);
    let guest_handle = guest["tokens"]["refresh_token"].as_str().expect("guest handle");
    assert!(guest_handle.starts_with("gitvane-refresh-"));
    assert_ne!(guest_handle, NEW_REFRESH);
    assert_ne!(guest_handle, OLD_REFRESH);
    assert_eq!(disk["tokens"]["access_token"], FRESH_ACCESS);
    assert_eq!(disk["tokens"]["refresh_token"], NEW_REFRESH);
    let refreshed_at = disk["last_refresh"].as_str().expect("last refresh");
    assert_ne!(refreshed_at, "2026-10-12T00:00:00Z");
    assert_eq!(guest["last_refresh"], refreshed_at);
    assert!(chrono::DateTime::parse_from_rfc3339(refreshed_at).is_ok());
    assert_ne!(serde_json::to_vec(&disk).expect("disk JSON"), original);
    let direct: Value = serde_json::from_slice(
        &std::fs::read(directory.join("auth.json")).expect("base credential"),
    )
    .expect("direct auth JSON");
    assert_eq!(serde_json::to_vec(&direct).expect("direct JSON"), original);
    assert_eq!(
        std::fs::metadata(directory.join(MANAGED_CREDENTIAL_FILE))
            .expect("managed credential metadata")
            .permissions()
            .mode()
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_refresh_held_by_another_process_is_awaited_and_not_repeated() {
    let (_root, profile_root, directory, original) = fixture();
    let holder = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE_MODE)
        .open(directory.join(MANAGED_CREDENTIAL_LOCK_FILE))
        .expect("lock file");
    holder.lock().expect("lock held by the other process");
    let (network, mock) = transport(
        StatusCode::OK,
        json!({ "access_token": FRESH_ACCESS, "refresh_token": NEW_REFRESH }),
    );
    let path = directory.join("auth.json");
    let staging = tokio::spawn(async move {
        prepare_guest_subscription_credential(
            AccountToolKind::Codex,
            &profile_root,
            &directory,
            &network,
        )
        .await
    });
    tokio::time::sleep(LOCK_HOLD).await;
    let finished_while_held = staging.is_finished();
    let mut rotated: Value = serde_json::from_slice(&original).expect("credential");
    rotated["tokens"]["access_token"] = Value::String(FRESH_ACCESS.to_owned());
    rotated["tokens"]["refresh_token"] = Value::String("rotated-elsewhere".to_owned());
    std::fs::write(path, serde_json::to_vec(&rotated).expect("rotated JSON"))
        .expect("credential rotated by the other process");
    drop(holder);
    let outcome = staging.await.expect("staging task");
    assert_eq!(mock.requests.lock().expect("requests").len(), 0);
    assert!(!finished_while_held);
    let guest: Value =
        serde_json::from_slice(&outcome.expect("guest credential")).expect("guest JSON");
    assert_eq!(guest["tokens"]["access_token"], FRESH_ACCESS);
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
async fn guest_codex_renewal_rotates_the_managed_refresh_token() {
    let (_root, profile_root, directory, original) = fixture();
    let mut credential: Value = serde_json::from_slice(&original).expect("credential");
    credential["tokens"]["access_token"] = Value::String(FRESH_ACCESS.to_owned());
    let current = serde_json::to_vec(&credential).expect("credential JSON");
    std::fs::write(directory.join("auth.json"), &current).expect("fresh credential");
    let (network, mock) = transport(StatusCode::OK, json!({}));
    let guest = prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await
    .expect("guest credential");
    let guest: Value = serde_json::from_slice(&guest).expect("guest JSON");
    let guest_handle = guest["tokens"]["refresh_token"].as_str().expect("guest handle");
    assert_ne!(guest_handle, OLD_REFRESH);
    assert_eq!(std::fs::read(directory.join("auth.json")).expect("stored credential"), current);
    let request = serde_json::to_vec(&json!({
        "grant_type": "refresh_token",
        "client_id": "app_EMoamEEZ73f0CkXaXp7hrann",
        "refresh_token": guest_handle,
    }))
    .expect("renewal request");
    let pending = begin_guest_codex_refresh(&profile_root, &directory, &request)
        .await
        .expect("pending renewal");
    let outbound: Value = serde_json::from_slice(pending.outbound_body()).expect("outbound JSON");
    assert_eq!(outbound["refresh_token"], OLD_REFRESH);
    let response = serde_json::to_vec(&json!({
        "access_token": FRESH_ACCESS,
        "refresh_token": NEW_REFRESH,
    }))
    .expect("renewal response");
    let guest_response = settle_guest_codex_refresh(pending, StatusCode::OK.as_u16(), &response)
        .expect("settled renewal");
    let guest_response: Value = serde_json::from_slice(&guest_response).expect("guest response");
    assert_eq!(guest_response["refresh_token"], guest_handle);
    let managed = read_selected_cli_credential(AccountToolKind::Codex, &profile_root, &directory)
        .expect("managed credential");
    let managed: Value = serde_json::from_slice(&managed).expect("managed JSON");
    assert_eq!(managed["tokens"]["refresh_token"], NEW_REFRESH);
    assert_eq!(std::fs::read(directory.join("auth.json")).expect("base credential"), current);
    assert_eq!(mock.requests.lock().expect("requests").len(), 0);
    let pending = begin_guest_codex_refresh(&profile_root, &directory, &request)
        .await
        .expect("second guest renewal");
    let outbound: Value = serde_json::from_slice(pending.outbound_body()).expect("outbound JSON");
    assert_eq!(outbound["refresh_token"], NEW_REFRESH);
}

#[tokio::test]
async fn an_unreachable_token_endpoint_is_not_reported_as_an_expired_sign_in() {
    for answer in [
        Err(TransportFault::new(ConnectionFailure::Dns)),
        Ok(reply(StatusCode::SERVICE_UNAVAILABLE, &json!({}))),
    ] {
        let (_root, profile_root, directory, original) = fixture();
        let held = held_transport(answer);
        held.release.notify_one();
        let network: Arc<dyn HttpTransport> = held;
        let outcome = prepare_guest_subscription_credential(
            AccountToolKind::Codex,
            &profile_root,
            &directory,
            &network,
        )
        .await;
        assert!(matches!(outcome, Err(Error::SubscriptionRefreshInterrupted)));
        assert_eq!(std::fs::read(directory.join("auth.json")).expect("credential"), original);
    }
}

#[tokio::test]
async fn a_cancelled_codex_staging_still_stores_the_rotated_token() {
    let (_root, profile_root, directory, _) = fixture();
    let held = held_transport(Ok(reply(
        StatusCode::OK,
        &json!({ "access_token": FRESH_ACCESS, "refresh_token": NEW_REFRESH }),
    )));
    let staging = tokio::spawn({
        let network: Arc<dyn HttpTransport> = held.clone();
        let (profile_root, directory) = (profile_root.clone(), directory.clone());
        async move {
            prepare_guest_subscription_credential(
                AccountToolKind::Codex,
                &profile_root,
                &directory,
                &network,
            )
            .await
        }
    });
    held.entered.notified().await;
    staging.abort();
    assert!(staging.await.expect_err("cancelled staging").is_cancelled());
    held.release.notify_one();
    let lock = lock_codex_credential(&profile_root, &directory, SETTLE_WAIT)
        .await
        .expect("refresh lock released");
    drop(lock);
    let stored = read_selected_cli_credential(AccountToolKind::Codex, &profile_root, &directory)
        .expect("stored credential");
    let stored: Value = serde_json::from_slice(&stored).expect("stored JSON");
    assert_eq!(stored["tokens"]["refresh_token"], NEW_REFRESH);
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

#[tokio::test]
async fn concurrent_codex_login_is_preserved_during_refresh() {
    let (_root, profile_root, directory, original) = fixture();
    let mut replacement: Value = serde_json::from_slice(&original).expect("credential");
    replacement["tokens"]["access_token"] = Value::String(FRESH_ACCESS.to_owned());
    replacement["tokens"]["refresh_token"] = Value::String("host-rotated".to_owned());
    let replacement = serde_json::to_vec(&replacement).expect("replacement");
    let path = directory.join("auth.json");
    let expected = replacement.clone();
    let (network, mock) = transport(
        StatusCode::OK,
        json!({ "access_token": FRESH_ACCESS, "refresh_token": NEW_REFRESH }),
    );
    *mock.on_send.lock().expect("on_send") = Some(Box::new(move || {
        std::fs::write(path, replacement).expect("concurrent login");
    }));
    let outcome = prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await;
    assert!(matches!(outcome, Err(Error::SubscriptionRefreshInterrupted)));
    assert_eq!(std::fs::read(directory.join("auth.json")).expect("credential"), expected);
    assert_eq!(mock.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn missing_original_access_account_claim_uses_id_token_identity() {
    let (_root, profile_root, directory, original) = fixture();
    let mut credential: Value = serde_json::from_slice(&original).expect("credential");
    credential["tokens"]["access_token"] = Value::String(EXPIRED_ACCESS_WITHOUT_ACCOUNT.to_owned());
    credential["tokens"].as_object_mut().expect("tokens").remove("account_id");
    std::fs::write(directory.join("auth.json"), serde_json::to_vec(&credential).expect("json"))
        .expect("credential");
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
async fn mismatched_refreshed_id_token_refuses_staging() {
    let (_root, profile_root, directory, original) = fixture();
    let claims = json!({
        "exp": 4102444800_u64,
        "https://api.openai.com/auth": { "chatgpt_account_id": "other-account" }
    });
    let mismatched_id = format!(
        "e30.{}.c2ln",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("claims"))
    );
    let (network, mock) = transport(
        StatusCode::OK,
        json!({
            "access_token": FRESH_ACCESS,
            "refresh_token": NEW_REFRESH,
            "id_token": mismatched_id
        }),
    );
    let outcome = prepare_guest_subscription_credential(
        AccountToolKind::Codex,
        &profile_root,
        &directory,
        &network,
    )
    .await;
    assert!(matches!(outcome, Err(Error::SubscriptionRefreshInterrupted)));
    assert_eq!(std::fs::read(directory.join("auth.json")).expect("credential"), original);
    assert_eq!(mock.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn refreshed_id_token_without_optional_claims_is_accepted() {
    let (_root, profile_root, directory, _) = fixture();
    let (network, mock) = transport(
        StatusCode::OK,
        json!({
            "access_token": FRESH_ACCESS,
            "refresh_token": NEW_REFRESH,
            "id_token": "e30.e30.c2ln"
        }),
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
    assert_eq!(guest["tokens"]["id_token"], "e30.e30.c2ln");
    assert_ne!(guest["tokens"]["refresh_token"], NEW_REFRESH);
    assert_eq!(mock.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn claude_guest_credential_excludes_refresh_token() {
    let (_root, profile_root, directory, _) = fixture();
    let original = serde_json::to_vec(&json!({
        "claudeAiOauth": {
            "accessToken": "fixture-access",
            "refreshToken": "fixture-refresh",
            "expiresAt": 4102444800000_u64
        }
    }))
    .expect("credential");
    std::fs::write(directory.join(".credentials.json"), &original).expect("credential");
    let (network, mock) = transport(StatusCode::OK, json!({}));
    let guest = prepare_guest_subscription_credential(
        AccountToolKind::ClaudeCode,
        &profile_root,
        &directory,
        &network,
    )
    .await
    .expect("guest credential");
    let guest: Value = serde_json::from_slice(&guest).expect("guest json");
    assert_eq!(guest["claudeAiOauth"]["accessToken"], "fixture-access");
    assert!(guest["claudeAiOauth"].get("refreshToken").is_none());
    assert_eq!(std::fs::read(directory.join(".credentials.json")).expect("credential"), original);
    assert_eq!(mock.requests.lock().expect("requests").len(), 0);

    let mut expired: Value = serde_json::from_slice(&original).expect("credential");
    expired["claudeAiOauth"]["expiresAt"] = Value::from(0_u64);
    std::fs::write(
        directory.join(".credentials.json"),
        serde_json::to_vec(&expired).expect("json"),
    )
    .expect("expired credential");
    let outcome = prepare_guest_subscription_credential(
        AccountToolKind::ClaudeCode,
        &profile_root,
        &directory,
        &network,
    )
    .await;
    assert!(matches!(
        outcome,
        Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
    ));
    assert_eq!(mock.requests.lock().expect("requests").len(), 0);
}
