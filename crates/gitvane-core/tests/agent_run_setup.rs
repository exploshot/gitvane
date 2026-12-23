use agents::read_selected_cli_credential;
use gitvane_core::agent_run_setup::{
    guest_image_installed, locate_installed_bundle, selected_cli_profile_for_account,
};
#[cfg(target_os = "linux")]
use gitvane_core::agent_run_setup::{
    packaged_cli_resource_directory, packaged_gui_resource_directory,
};
use gitvane_core::model_providers::model_provider_profile_root;
use providers::transport::{
    HttpResponse, HttpTransport, ReqwestTransport, ResponseFuture, TransportConfig,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{AgentRunError, AgentToolingRejection, Error, MicroVmStage};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use std::sync::{Arc, Mutex};
use store::{AccountRegistryMutation, open_app_sql_store};

const FIRST_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001536";
const SECOND_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001537";
const ACCOUNT_CONCURRENCY: usize = 1;
const ACCOUNT_TIMESTAMP: i64 = 1;
const VALID_ACCESS_TOKEN: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDAsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJmaXh0dXJlLWFjY291bnQifX0.c2ln";
const EXPIRED_ACCESS_TOKEN: &str = "e30.eyJleHAiOjk0NjY4NDgwMCwiaHR0cHM6Ly9hcGkub3BlbmFpLmNvbS9hdXRoIjp7ImNoYXRncHRfYWNjb3VudF9pZCI6ImZpeHR1cmUtYWNjb3VudCJ9fQ.c2ln";

struct SelectionRefreshTransport {
    status: StatusCode,
    requests: Mutex<Vec<Request>>,
}

impl HttpTransport for SelectionRefreshTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.requests.lock().expect("requests").push(request);
        let status = self.status;
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                headers: HeaderMap::new(),
                body: serde_json::to_vec(&serde_json::json!({
                    "access_token": VALID_ACCESS_TOKEN,
                    "refresh_token": "rotated-refresh"
                }))
                .expect("response"),
            })
        })
    }
}

#[cfg(target_os = "linux")]
#[test]
fn cli_and_gui_resources_do_not_fall_back_to_another_linux_installation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("relocated/usr/bin/ngg");
    let other_resources = directory.path().join("other/usr/lib/GitVane");
    std::fs::create_dir_all(executable.parent().expect("relocated bin directory"))
        .expect("relocated bin directory");
    std::fs::create_dir_all(&other_resources).expect("other resources");
    let missing_resources = directory.path().join("relocated/usr/lib/GitVane");
    assert_eq!(packaged_cli_resource_directory(&executable).expect("CLI resources missing"), None);
    assert!(other_resources.exists());
    assert_eq!(packaged_gui_resource_directory(&executable).expect("GUI resources missing"), None);
    assert_eq!(
        packaged_gui_resource_directory(std::path::Path::new("ngg"))
            .expect("GUI executable unavailable"),
        None
    );
    std::fs::create_dir_all(&missing_resources).expect("current resources");
    assert_eq!(
        packaged_gui_resource_directory(&executable).expect("GUI resources present"),
        Some(missing_resources.clone())
    );
    assert_eq!(
        packaged_cli_resource_directory(&executable).expect("CLI resources present"),
        packaged_gui_resource_directory(&executable).expect("GUI resources present")
    );
}

#[test]
fn installed_invalid_guest_bundle_reports_typed_refusal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(directory.path().join("guest-image")).expect("guest directory");
    std::fs::write(directory.path().join("guest-image/manifest.json"), b"fixture")
        .expect("guest manifest");
    assert!(guest_image_installed(directory.path()).expect("installed guest image"));
    assert!(matches!(
        locate_installed_bundle(&resources, directory.path()),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, .. })
    ));
}

fn profile(id: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::Codex,
        label: id.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: ACCOUNT_CONCURRENCY,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    }
}

#[tokio::test]
async fn selected_cli_profile_refreshes_expired_token_and_refuses_failed_refresh() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let selected = profile(SECOND_ACCOUNT_ID);
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(selected.clone()),
        )
        .expect("selected account");
    let (registry, _) = store.load_configured_account_registry_revision().expect("registry");
    let selected_path =
        model_provider_profile_root(directory.path()).join(selected.directory_name());
    std::fs::create_dir_all(&selected_path).expect("selected directory");
    let credential = serde_json::to_vec(&serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": EXPIRED_ACCESS_TOKEN,
            "refresh_token": "old-refresh",
            "account_id": "fixture-account"
        },
        "last_refresh": "2026-10-12T00:00:00Z"
    }))
    .expect("credential");
    let path = selected_path.join("auth.json");
    std::fs::write(&path, &credential).expect("expired credential");
    let success = Arc::new(SelectionRefreshTransport {
        status: StatusCode::OK,
        requests: Mutex::new(Vec::new()),
    });
    let network: Arc<dyn HttpTransport> = success.clone();
    assert!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &network)
            .await
            .is_ok()
    );
    let stored: serde_json::Value = serde_json::from_slice(
        &read_selected_cli_credential(
            AccountToolKind::Codex,
            &model_provider_profile_root(directory.path()),
            &selected_path,
        )
        .expect("stored credential"),
    )
    .expect("stored json");
    assert_eq!(stored["tokens"]["access_token"], VALID_ACCESS_TOKEN);
    assert_eq!(stored["tokens"]["refresh_token"], "rotated-refresh");
    assert_eq!(success.requests.lock().expect("requests").len(), 1);

    assert_eq!(std::fs::read(&path).expect("base credential"), credential);
    let expired_again = String::from_utf8(credential.clone())
        .expect("utf8 credential")
        .replace("old-refresh", "older-refresh");
    std::fs::write(&path, &expired_again).expect("restore expired credential");
    let failed = Arc::new(SelectionRefreshTransport {
        status: StatusCode::UNAUTHORIZED,
        requests: Mutex::new(Vec::new()),
    });
    let network: Arc<dyn HttpTransport> = failed.clone();
    let outcome =
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &network).await;
    assert!(matches!(
        outcome,
        Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
    ));
    assert_eq!(std::fs::read(&path).expect("stored credential"), expired_again.as_bytes());
    let effective = read_selected_cli_credential(
        AccountToolKind::Codex,
        &model_provider_profile_root(directory.path()),
        &selected_path,
    )
    .expect("effective credential");
    assert_eq!(effective, expired_again.as_bytes());
    assert_eq!(failed.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn selected_cli_profile_reads_configured_root_only_for_the_leased_account() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(TransportConfig::default()).expect("transport"));
    let credential = serde_json::to_vec(&serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": { "access_token": VALID_ACCESS_TOKEN, "refresh_token": "fixture-refresh" },
        "last_refresh": "2026-10-28T00:00:00Z"
    }))
    .expect("credential");
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty registry");
    let selected = profile(SECOND_ACCOUNT_ID);
    let unavailable = profile(FIRST_ACCOUNT_ID);
    let selected_path =
        model_provider_profile_root(directory.path()).join(selected.directory_name());
    std::fs::create_dir_all(&selected_path).expect("selected directory");
    std::fs::write(selected_path.join("auth.json"), &credential).expect("selected credential");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(unavailable.clone()),
        )
        .expect("first account");
    let (_, revision) = store.load_configured_account_registry_revision().expect("first revision");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(selected.clone()),
        )
        .expect("selected account");
    let (registry, _) = store.load_configured_account_registry_revision().expect("registry");
    assert!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await
            .is_ok()
    );
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &unavailable.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    std::fs::remove_file(selected_path.join("auth.json")).expect("remove credential");
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    let misplaced_path = directory.path().join(selected.directory_name());
    std::fs::create_dir(&misplaced_path).expect("misplaced directory");
    std::fs::write(misplaced_path.join("auth.json"), b"{\"misplaced\":true}")
        .expect("misplaced credential");
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    std::fs::write(selected_path.join("auth.json"), &credential).expect("restore credential");
    let (_, revision) = store.load_configured_account_registry_revision().expect("revision");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: selected.id.clone(), enabled: false },
        )
        .expect("disable selected account");
    let (registry, _) = store.load_configured_account_registry_revision().expect("disabled");
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
}
