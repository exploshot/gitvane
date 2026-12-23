use gitvane_core::agent_run_egress::ProviderSessionGateway;
use gitvane_core::agent_run_host_key::HostKeyAddress;
use providers::egress::{PinnedHttpsTransport, ProfileCredentials, Resolver};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::AgentRunId;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use store::AccountRegistryMutation;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct RefusingResolver(Arc<AtomicUsize>);

impl Resolver for RefusingResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<std::net::IpAddr>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied,
        })
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

async fn refused(authority: &str, request: &str) {
    tokio::time::timeout(SOCKET_TIMEOUT, async {
        let mut socket = TcpStream::connect(authority).await.expect("loopback connection");
        socket.write_all(request.as_bytes()).await.expect("request");
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).await.expect("response");
        assert!(reply.starts_with(b"HTTP/1.1 403 Forbidden\r\n"));
    })
    .await
    .expect("bounded refusal");
}

#[tokio::test]
async fn host_key_address_refuses_untrusted_requests_and_stays_bound_after_revoke() {
    let root = tempfile::tempdir_in(std::env::current_dir().expect("worktree")).expect("fixture");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let account = AccountProfile {
        id: AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account"),
        tool: AccountToolKind::ClaudeCode,
        label: "loopback fixture".to_owned(),
        credential: AccountCredentialReference::ApiKey {
            handle: "keychain:nonexistent-host-key-fixture".to_owned(),
        },
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::OnlyWhenChosen,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    };
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(account.clone()))
        .expect("account registration");
    let registry = store.load_configured_account_registry().expect("registered accounts");
    assert_eq!(registry.accounts().len(), 1);
    let (policy, credentials) = ProfileCredentials::for_key_account(&account).expect("key filter");
    assert_eq!(policy.hosts().len(), registry.accounts().len());
    assert_eq!(policy.hosts()[0].host(), "api.anthropic.com");
    assert_eq!(credentials.model_hosts(), vec![policy.hosts()[0].host().to_owned()]);
    assert!(credentials.model_request_url(ACCOUNT_ID, "/v1/messages").is_ok());
    assert!(credentials.model_request_url(ACCOUNT_ID, "/v1/models").is_ok());
    assert!(credentials.model_request_url(ACCOUNT_ID, "/v1/../admin").is_err());
    let mut routed = account.clone();
    routed.tool = AccountToolKind::Codex;
    routed.credential = AccountCredentialReference::OpenAiCompatible {
        handle: "keychain:nonexistent-host-key-fixture".to_owned(),
        url: shared_types::account_registry::OPENROUTER_SERVICE_URL.to_owned(),
        model: "vendor/coder".to_owned(),
    };
    let (routed_policy, routed_credentials) =
        ProfileCredentials::for_key_account(&routed).expect("routed filter");
    assert_eq!(routed_policy.hosts().len(), registry.accounts().len());
    assert_eq!(routed_policy.hosts()[0].host(), "openrouter.ai");
    assert_eq!(
        routed_credentials.model_request_url(ACCOUNT_ID, "/v1/responses").expect("routed resource"),
        "https://api.openai.com/v1/responses"
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let gateway = ProviderSessionGateway::configured_with_components(
        Arc::clone(&store),
        Arc::new(RefusingResolver(Arc::clone(&calls))),
        Arc::new(PinnedHttpsTransport),
    );
    let run = AgentRunId::generate().expect("run id");
    let address =
        HostKeyAddress::open(gateway, account.id.clone(), run).await.expect("local address");
    let authority = address.base_url().strip_prefix("http://").expect("plain HTTP");
    assert!(authority.starts_with("127.0.0.1:"));
    assert!(std::net::TcpListener::bind(authority).is_err());
    let value = address.run_value().as_str();
    assert_eq!(value.len(), 43);
    assert_ne!(value, "gitvane-managed-key");
    let valid = format!(
        "GET /v1/models HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {value}\r\n\r\n"
    );
    refused(authority, &valid).await;
    refused(authority, &valid.replace("Authorization: Bearer ", "x-api-key: ")).await;
    let admitted_calls = calls.load(Ordering::SeqCst);
    assert!(admitted_calls > 0);
    let cases = [
        valid.replace(value, "wrong-value"),
        format!("GET /v1/models HTTP/1.1\r\nHost: {authority}\r\n\r\n"),
        valid.replace(authority, "foreign.example:1234"),
        valid.replace("\r\n\r\n", "\r\nOrigin: http://foreign.example\r\n\r\n"),
        valid.replace("/v1/models", "/v1/not-a-model-resource"),
        valid.replace("/v1/models", "http://api.anthropic.com/v1/models"),
        valid.replace("GET /v1/models", "CONNECT api.anthropic.com:443"),
        valid.replace("\r\n\r\n", "\r\nUpgrade: websocket\r\n\r\n"),
        valid.replace("\r\n\r\n", "\r\nConnection: Upgrade\r\n\r\n"),
        valid.replace("\r\n\r\n", "\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n"),
        valid.replace("\r\n\r\n", "\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n"),
    ];
    assert!(cases.len() > registry.accounts().len());
    for request in &cases {
        refused(authority, request).await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), admitted_calls);
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: account.id.clone(), enabled: false },
        )
        .expect("disable account");
    refused(authority, &valid).await;
    assert_eq!(calls.load(Ordering::SeqCst), admitted_calls);
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: account.id.clone(), enabled: true },
        )
        .expect("enable account");
    refused(authority, &valid).await;
    let admitted_again = calls.load(Ordering::SeqCst);
    assert!(admitted_again > admitted_calls);
    address.revoke();
    address.revoke();
    assert!(std::net::TcpListener::bind(authority).is_err());
    refused(authority, &valid).await;
    refused(authority, &valid.replace("Authorization: Bearer ", "x-api-key: ")).await;
    for request in &cases {
        refused(authority, request).await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), admitted_again);
    let another = HostKeyAddress::open(
        ProviderSessionGateway::configured_with_components(
            Arc::clone(&store),
            Arc::new(RefusingResolver(Arc::clone(&calls))),
            Arc::new(PinnedHttpsTransport),
        ),
        AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account"),
        run,
    )
    .await;
    let another = another.expect("another start");
    assert!(another.run_value().as_str() != value);
    let unavailable =
        Error::ModelKeyRefused { reason: shared_errors::ModelKeyRefusal::LocalAddressUnavailable };
    assert_eq!(unavailable.code(), "model_key_local_address_unavailable");
    assert_ne!(another.base_url(), address.base_url());
}
