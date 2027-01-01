use crate::credential_cause_grouping::eager_service;
use crate::record_seed::SeedStore;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use gitvane_core::provider_adapter::{ProviderTransportFactory, SystemProviderTransportFactory};
use gitvane_core::provider_service::ProviderService;
use gitvane_core::review_analysis::{get_review_analysis_manifest, resolve_review_record};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::WorkspaceReview;
use shared_types::provider::{
    ProviderAccount, ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderProfile,
    ProviderTokenKind,
};
const CONNECTION_ID: &str = "github|https://api.github.com:443|1807";
const ACCOUNT_ID: &str = "1807";
const ACCOUNT_NUMBER: u64 = 1807;
const CREDENTIAL: &str = "test-credential";
const INITIAL_READS: usize = 1;
const REREADS_BY_ONE_CONNECTION: usize = INITIAL_READS + 1;
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECOND_HEAD_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REMOTE_ID: &str = "42";
const FULL_PATH: &str = "reviewer/repository";
const REVIEW_NUMBER: u64 = 7;
const LOCAL_READ_DEADLINE: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_millis(100);

#[derive(Default)]
struct CountingCredentials {
    reads: AtomicUsize,
    pending: AtomicBool,
    refused: AtomicBool,
}

impl ApiCredentialStore for CountingCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.pending.load(Ordering::SeqCst) {
            return Err(Error::CredentialStoreUnavailable {
                reason: CredentialStoreUnavailableReason::Slow,
            });
        }
        if self.refused.load(Ordering::SeqCst) {
            return Err(Error::CredentialStoreUnavailable {
                reason: CredentialStoreUnavailableReason::Denied,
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

struct AccountTransports;

impl ProviderTransportFactory for AccountTransports {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::new(AccountTransport))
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

fn deferred_service(
    sql: &Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
) -> Result<ProviderService> {
    ProviderService::deferred_with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        credentials,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemProviderTransportFactory),
        SpendCaller::ManualRefresh,
    )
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
    let service = Arc::new(deferred_service(&sql, credentials).expect("deferred provider service"));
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
                token: CREDENTIAL.to_owned().into(),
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
    let service = eager_service(&sql, credentials.clone()).expect("provider service");
    let unavailable = service.accounts().await.expect("account listing");
    assert_eq!(unavailable.unavailable.len(), 1);
    assert!(matches!(
        service.review_capture_connection(CONNECTION_ID).await,
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
    assert!(matches!(
        service.connection(CONNECTION_ID).await,
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
    let review = WorkspaceReview {
        connection_id: CONNECTION_ID.to_owned(),
        remote_id: REMOTE_ID.to_owned(),
        full_path: FULL_PATH.to_owned(),
        number: REVIEW_NUMBER,
    };
    assert!(matches!(
        get_review_analysis_manifest(&review, &sql, &service).await,
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));
    assert_eq!(credentials.reads.load(Ordering::SeqCst), REREADS_BY_ONE_CONNECTION);

    credentials.pending.store(false, Ordering::SeqCst);
    let available = service.restore().await.expect("approved account restored");
    assert_eq!(available.accounts.len(), 1);
    let reads_after_approval = credentials.reads.load(Ordering::SeqCst);
    assert_eq!(reads_after_approval, REREADS_BY_ONE_CONNECTION + 1);
    let account_id = store::RecordId::parse(&available.accounts[0].provider_account_id)
        .expect("registered account id");
    let repository_id = store::RecordId::generate().expect("repository id");
    sql.seed_provider_repository(store::ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    })
    .await
    .expect("repository stored");
    let mut pull_request = store::PullRequestRecord {
        remote_pull_request_id: REVIEW_NUMBER.to_string(),
        number: i32::try_from(REVIEW_NUMBER).expect("review number"),
        base_oid: Some(store::CommitOid::parse(BASE_OID).expect("base")),
        ..crate::record_seed::open_pull_request(
            store::RecordId::generate().expect("pull request id"),
            repository_id,
            store::CommitOid::parse(FIRST_HEAD_OID).expect("first head"),
        )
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

fn waiting_service(
    sql: &Arc<store::SqlStore>,
    credentials: Arc<CountingCredentials>,
) -> ProviderService {
    store::put_provider_profile(sql, &profile()).expect("provider profile");
    credentials.pending.store(true, Ordering::SeqCst);
    ProviderService::with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        credentials,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(AccountTransports),
        SpendCaller::ManualRefresh,
    )
    .expect("provider service")
}

#[tokio::test]
async fn an_answer_after_the_deadline_is_read_by_the_same_service() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let credentials = Arc::new(CountingCredentials::default());
    let service = waiting_service(&sql, credentials.clone());
    assert!(matches!(
        service.connection(CONNECTION_ID).await,
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Slow })
    ));

    credentials.pending.store(false, Ordering::SeqCst);
    let (first, second) =
        tokio::join!(service.connection(CONNECTION_ID), service.connection(CONNECTION_ID));

    assert!(first.is_ok() && second.is_ok());
    assert_eq!(credentials.reads.load(Ordering::SeqCst), REREADS_BY_ONE_CONNECTION + 1);
}

#[tokio::test]
async fn a_refusal_after_the_deadline_is_asked_again_only_on_request() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let credentials = Arc::new(CountingCredentials::default());
    let service = waiting_service(&sql, credentials.clone());
    credentials.pending.store(false, Ordering::SeqCst);
    credentials.refused.store(true, Ordering::SeqCst);
    let denied = |result: Result<()>| {
        matches!(
            result,
            Err(Error::CredentialStoreUnavailable {
                reason: CredentialStoreUnavailableReason::Denied
            })
        )
    };
    assert!(denied(service.connection(CONNECTION_ID).await.map(drop)));
    let reads = credentials.reads.load(Ordering::SeqCst);
    assert!(denied(service.connection(CONNECTION_ID).await.map(drop)));
    assert_eq!(credentials.reads.load(Ordering::SeqCst), reads);

    credentials.refused.store(false, Ordering::SeqCst);
    service.restore().await.expect("asked again");

    assert!(service.connection(CONNECTION_ID).await.is_ok());
}

struct HeldSecondRead {
    reads: AtomicUsize,
    started: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ApiCredentialStore for HeldSecondRead {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        let waiting = Err(Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::Slow,
        });
        match self.reads.fetch_add(1, Ordering::SeqCst) {
            0 => waiting,
            1 => {
                self.started.send(()).expect("read started");
                self.release.lock().expect("release lock").recv().expect("released");
                waiting
            }
            _ => ApiToken::new(CREDENTIAL),
        }
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_caller_after_the_answer_does_not_take_the_result_of_an_older_read() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let (started, has_started) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let credentials =
        Arc::new(HeldSecondRead { reads: AtomicUsize::new(0), started, release: Mutex::new(held) });
    let service = Arc::new(
        ProviderService::with_dependencies(
            Arc::clone(&sql),
            Arc::clone(&sql),
            credentials,
            Arc::new(OsOAuthCredentialStore),
            Arc::new(AccountTransports),
            SpendCaller::ManualRefresh,
        )
        .expect("provider service"),
    );
    let connect = |service: Arc<ProviderService>| {
        tokio::spawn(async move { service.connection(CONNECTION_ID).await.map(drop) })
    };
    let older = connect(Arc::clone(&service));
    tokio::task::spawn_blocking(move || has_started.recv_timeout(LOCAL_READ_DEADLINE))
        .await
        .expect("start task")
        .expect("older read started");
    let later = connect(Arc::clone(&service));
    tokio::time::sleep(SETTLE).await;
    release.send(()).expect("release the older read");

    assert!(older.await.expect("older caller").is_err());
    assert!(later.await.expect("later caller").is_ok());
}

#[tokio::test]
async fn a_restore_dropped_half_way_is_no_keychain_wait() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    store::put_provider_profile(&sql, &profile()).expect("provider profile");
    let reader = ProviderService::with_dependencies(
        Arc::clone(&sql),
        Arc::clone(&sql),
        Arc::new(CountingCredentials::default()),
        Arc::new(OsOAuthCredentialStore),
        Arc::new(AccountTransports),
        SpendCaller::ManualRefresh,
    )
    .expect("provider service");
    assert_eq!(reader.accounts().await.expect("accounts").accounts.len(), 1);
    let (started_tx, _started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let credentials =
        Arc::new(StalledCredentials { started: started_tx, release: Mutex::new(release_rx) });
    let service = deferred_service(&sql, credentials).expect("deferred provider service");

    let dropped = tokio::time::timeout(SETTLE, service.restore()).await;
    release_tx.send(()).expect("release credential access");
    let stored = service.stored_account_id(CONNECTION_ID).await;

    assert!(dropped.is_err());
    assert!(matches!(stored, Err(Error::ProviderAccountNotConnected)));
}
