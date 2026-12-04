use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use gitvane_core::provider_service::ProviderService;
use gitvane_core::review_analysis::{
    get_review_analysis_manifest, get_review_file_diff_for_review, resolve_review_record,
};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderProfile,
    ProviderTokenKind,
};
use shared_types::{ReviewAnalysisScope, WorkspaceReview};
use workspace_runtime::repository_scope::RepositoryScope;

const CONNECTION_ID: &str = "github|https://api.github.com:443|1807";
const ACCOUNT_ID: &str = "1807";
const ACCOUNT_NUMBER: u64 = 1807;
const CREDENTIAL: &str = "test-credential";
const INITIAL_READS: usize = 1;
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECOND_HEAD_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REMOTE_ID: &str = "42";
const FULL_PATH: &str = "reviewer/repository";
const REVIEW_NUMBER: u64 = 7;
const FILE_ID: &str = "review-file";
const LOCAL_READ_DEADLINE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct CountingCredentials {
    reads: AtomicUsize,
    pending: AtomicBool,
}

impl ApiCredentialStore for CountingCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.pending.load(Ordering::SeqCst) {
            return Err(Error::CredentialStoreUnavailable {
                reason: CredentialStoreUnavailableReason::PromptPending,
            });
        }
        ApiToken::new(CREDENTIAL)
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

struct StalledCredentials {
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ApiCredentialStore for StalledCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        self.started.send(()).map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        self.release.lock().expect("release lock").recv().map_err(|error| Error::Provider {
            provider: "fixture".into(),
            detail: error.to_string(),
        })?;
        ApiToken::new(CREDENTIAL)
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

struct AccountTransport;

impl HttpTransport for AccountTransport {
    fn send(&self, _: Request) -> ResponseFuture<'_> {
        Box::pin(async {
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: serde_json::json!({ "id": ACCOUNT_NUMBER, "login": "reviewer" })
                    .to_string()
                    .into_bytes(),
            })
        })
    }
}

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "reviewer".to_owned(),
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
async fn connect_during_keychain_approval_survives_restore() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let population = store::list_provider_profiles(&sql).expect("profiles").profiles.len();
    assert!(population >= 1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let credentials =
        Arc::new(StalledCredentials { started: started_tx, release: Mutex::new(release_rx) });
    let service = Arc::new(
        ProviderService::deferred_with_credentials(
            Arc::clone(&sql),
            Arc::clone(&sql),
            credentials,
            SpendCaller::ManualRefresh,
        )
        .expect("deferred provider service"),
    );
    let restoring = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.restore().await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .expect("start task")
        .expect("credential access started");
    let connected = tokio::time::timeout(
        LOCAL_READ_DEADLINE,
        service.connect_with_transport(
            ProviderConnectRequest {
                kind: ProviderKind::GitHub,
                deployment: ProviderDeployment::Cloud,
                api_origin: "https://api.github.com".to_owned(),
                web_origin: "https://github.com".to_owned(),
                token: CREDENTIAL.to_owned(),
                token_kind: ProviderTokenKind::PersonalAccess,
                proxy: None,
                trusted_root_pem: None,
            },
            Arc::new(AccountTransport),
        ),
    )
    .await
    .expect("connect deadline")
    .expect("connected account");
    assert_eq!(connected.connection_id, CONNECTION_ID);
    let before = service.review_capture_connection(CONNECTION_ID).await.expect("live connection");
    release_tx.send(()).expect("release credential access");
    let listing = restoring.await.expect("restore task").expect("restored listing");
    assert_eq!(listing.accounts.len(), population);
    let after = service.review_capture_connection(CONNECTION_ID).await.expect("live connection");
    assert!(Arc::ptr_eq(&before, &after));
}

#[tokio::test]
async fn pending_credential_is_typed_and_connected_session_survives_pr_head_change() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let credentials = Arc::new(CountingCredentials::default());
    credentials.pending.store(true, Ordering::SeqCst);
    let service = ProviderService::with_credentials(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
        SpendCaller::ManualRefresh,
    )
    .expect("provider service");
    let unavailable = service.accounts().await.expect("account listing");
    assert_eq!(unavailable.unavailable.len(), 1);
    assert!(matches!(
        service.review_capture_connection(CONNECTION_ID).await,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending
        })
    ));
    assert!(matches!(
        service.connection(CONNECTION_ID).await,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending
        })
    ));
    let review = WorkspaceReview {
        connection_id: CONNECTION_ID.to_owned(),
        remote_id: REMOTE_ID.to_owned(),
        full_path: FULL_PATH.to_owned(),
        number: REVIEW_NUMBER,
    };
    assert!(matches!(
        get_review_analysis_manifest(&review, &sql, &service).await,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending
        })
    ));
    assert_eq!(credentials.reads.load(Ordering::SeqCst), INITIAL_READS);

    credentials.pending.store(false, Ordering::SeqCst);
    let available = service.restore().await.expect("approved account restored");
    assert_eq!(available.accounts.len(), 1);
    let reads_after_approval = credentials.reads.load(Ordering::SeqCst);
    assert_eq!(reads_after_approval, INITIAL_READS + 1);
    let account_id = store::RecordId::parse(&available.accounts[0].provider_account_id)
        .expect("registered account id");
    let repository_id = store::RecordId::generate().expect("repository id");
    sql.upsert_provider_repository(store::ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    })
    .await
    .expect("repository stored");
    let mut pull_request = store::PullRequestRecord {
        id: store::RecordId::generate().expect("pull request id"),
        provider_repository_id: repository_id,
        remote_pull_request_id: REVIEW_NUMBER.to_string(),
        number: i32::try_from(REVIEW_NUMBER).expect("review number"),
        title: "Review".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(FIRST_HEAD_OID).expect("first head"),
        fetched_at: 1,
        base_oid: Some(store::CommitOid::parse(BASE_OID).expect("base")),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    };
    sql.upsert_pull_request(pull_request.clone()).await.expect("first head stored");
    let (_, _, before) =
        resolve_review_record(&review, &sql, &service).await.expect("first review head");
    assert_eq!(before.head_oid.as_str(), FIRST_HEAD_OID);
    let reads_before_head_change = credentials.reads.load(Ordering::SeqCst);
    assert_eq!(reads_before_head_change, reads_after_approval);
    pull_request.head_oid = store::CommitOid::parse(SECOND_HEAD_OID).expect("second head");
    pull_request.fetched_at += 1;
    sql.upsert_pull_request(pull_request).await.expect("second head stored");
    let loaded = service.restore().await.expect("account load after head change");
    assert_eq!(loaded.accounts.len(), 1);
    let (_, _, after) =
        resolve_review_record(&review, &sql, &service).await.expect("second review head");
    assert_eq!(after.head_oid.as_str(), SECOND_HEAD_OID);
    assert!(matches!(
        get_review_analysis_manifest(&review, &sql, &service).await,
        Err(Error::RecordNotFound { .. })
    ));
    assert_eq!(credentials.reads.load(Ordering::SeqCst), reads_after_approval);
}

#[tokio::test]
async fn review_file_diff_preserves_pending_credential_reason_for_saved_account() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let available_credentials = Arc::new(CountingCredentials::default());
    let available_service = ProviderService::with_credentials(
        Arc::clone(&sql),
        Arc::clone(&sql),
        available_credentials as Arc<dyn ApiCredentialStore>,
        SpendCaller::ManualRefresh,
    )
    .expect("available provider service");
    let accounts = available_service.accounts().await.expect("registered account");
    assert_eq!(accounts.accounts.len(), 1);
    let account_id = accounts.accounts[0].provider_account_id.clone();

    let pending_credentials = Arc::new(CountingCredentials::default());
    pending_credentials.pending.store(true, Ordering::SeqCst);
    let pending_service = ProviderService::with_credentials(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&pending_credentials) as Arc<dyn ApiCredentialStore>,
        SpendCaller::ManualRefresh,
    )
    .expect("pending provider service");
    assert_eq!(pending_service.accounts().await.expect("pending accounts").unavailable.len(), 1);
    let scope = ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: account_id,
        provider_repository_id: REMOTE_ID.to_owned(),
        pull_request_id: REVIEW_NUMBER.to_string(),
        base_oid: BASE_OID.to_owned(),
        head_oid: FIRST_HEAD_OID.to_owned(),
    };
    assert!(matches!(
        get_review_file_diff_for_review(
            scope,
            FILE_ID.to_owned(),
            directory.path().to_path_buf(),
            &sql,
            &pending_service,
            Arc::new(RepositoryScope::default()),
            Arc::new(|| Ok(())),
        )
        .await,
        Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending
        })
    ));
    let unrelated_account_id = store::RecordId::generate().expect("unrelated account id");
    assert!(matches!(
        pending_service.require_registered_provider_account(unrelated_account_id.as_str()).await,
        Err(Error::Validation { .. })
    ));
    assert_eq!(pending_credentials.reads.load(Ordering::SeqCst), INITIAL_READS);
}

#[tokio::test]
async fn disconnect_clears_pending_credential_reason() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let credentials = Arc::new(CountingCredentials::default());
    credentials.pending.store(true, Ordering::SeqCst);
    let service = ProviderService::with_credentials(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
        SpendCaller::ManualRefresh,
    )
    .expect("provider service");
    assert_eq!(service.accounts().await.expect("pending account").unavailable.len(), 1);

    service.disconnect(CONNECTION_ID).await.expect("disconnect pending account");

    assert!(matches!(
        service.review_capture_connection(CONNECTION_ID).await,
        Err(Error::Validation { .. })
    ));
}

#[tokio::test]
async fn installation_clears_pending_credential_reason() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let credentials = Arc::new(CountingCredentials::default());
    credentials.pending.store(true, Ordering::SeqCst);
    let service = ProviderService::with_credentials(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
        SpendCaller::ManualRefresh,
    )
    .expect("provider service");
    assert_eq!(service.accounts().await.expect("pending account").unavailable.len(), 1);

    let connected = service
        .connect_with_transport(
            ProviderConnectRequest {
                kind: ProviderKind::GitHub,
                deployment: ProviderDeployment::Cloud,
                api_origin: "https://api.github.com".to_owned(),
                web_origin: "https://github.com".to_owned(),
                token: CREDENTIAL.to_owned(),
                token_kind: ProviderTokenKind::PersonalAccess,
                proxy: None,
                trusted_root_pem: None,
            },
            Arc::new(AccountTransport),
        )
        .await
        .expect("connected account");
    assert_eq!(connected.connection_id, CONNECTION_ID);
    service.disconnect_test_connection(CONNECTION_ID).await.expect("remove live connection");

    assert!(matches!(
        service.review_capture_connection(CONNECTION_ID).await,
        Err(Error::Validation { .. })
    ));
}
