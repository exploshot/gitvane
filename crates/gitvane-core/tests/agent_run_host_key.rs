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

fn account() -> AccountProfile {
    AccountProfile {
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
    }
}

fn registered(account: &AccountProfile) -> (tempfile::TempDir, Arc<store::SqlStore>) {
    let root = tempfile::tempdir().expect("fixture");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(account.clone()))
        .expect("account");
    (root, store)
}

async fn exchange(authority: &str, request: &str) -> Vec<u8> {
    tokio::time::timeout(SOCKET_TIMEOUT, async {
        let mut socket = TcpStream::connect(authority).await.expect("loopback connection");
        socket.write_all(request.as_bytes()).await.expect("request");
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).await.expect("response");
        reply
    })
    .await
    .expect("bounded reply")
}

async fn refused(authority: &str, request: &str) -> Vec<u8> {
    let reply = exchange(authority, request).await;
    assert!(reply.starts_with(b"HTTP/1.1 403 Forbidden\r\n"));
    reply
}

#[tokio::test]
async fn host_key_address_refuses_untrusted_requests_and_stays_bound_after_revoke() {
    let account = account();
    let (_root, store) = registered(&account);
    let registry = store.load_configured_account_registry().expect("registered accounts");
    assert_eq!(registry.accounts().len(), 1);
    let (policy, credentials) = ProfileCredentials::for_key_account(&account).expect("key filter");
    assert_eq!(policy.hosts().len(), registry.accounts().len());
    assert_eq!(policy.hosts()[0].host(), "api.anthropic.com");
    assert!(
        credentials.model_hosts().iter().map(|model| model.host()).eq([policy.hosts()[0].host()])
    );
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
    let reply = refused(authority, &valid).await;
    let body = reply.split(|byte| *byte == b'\n').next_back().expect("JSON body");
    let body: serde_json::Value = serde_json::from_slice(body).expect("client error envelope");
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "permission_error");
    assert!(address.refusal().borrow().is_none());
    let reason =
        Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied };
    assert_eq!(body["error"]["code"], reason.code());
    assert_eq!(body["error"]["message"], reason.to_string());
    assert!(!String::from_utf8(reply).expect("reply text").contains(value));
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
        valid.replace("\r\n\r\n", "\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n"),
    ];
    assert!(cases.len() > registry.accounts().len());
    for request in &cases {
        let reply = refused(authority, request).await;
        if request.contains("wrong-value") || !request.contains(value) {
            assert!(reply.ends_with(b"\r\n\r\n"));
        }
        assert!(address.refusal().borrow().is_none());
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
    assert_ne!(another.base_url(), address.base_url());
    let authority = authority.to_owned();
    another.close().await.expect("join second listener");
    address.close().await.expect("join listener");
    assert!(tokio::net::TcpListener::bind(authority).await.is_ok());
}

#[tokio::test]
async fn host_key_address_separates_headers_and_queues_authenticated_requests() {
    const STREAMS: usize = 32;
    const PENDING_HEADERS: usize = 64;
    const ADMISSION_TIMEOUT: Duration = Duration::from_secs(1);
    const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
    let exercise = async {
        let account = account();
        let (_root, store) = registered(&account);
        let calls = Arc::new(AtomicUsize::new(0));
        let gateway = ProviderSessionGateway::configured_with_components(
            Arc::clone(&store),
            Arc::new(RefusingResolver(Arc::clone(&calls))),
            Arc::new(PinnedHttpsTransport),
        );
        let address =
            HostKeyAddress::open(gateway, account.id, AgentRunId::generate().expect("run"))
                .await
                .expect("address");
        let authority = address.base_url().strip_prefix("http://").expect("HTTP");
        let request = format!(
            "POST /v1/messages HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\nContent-Length: 1\r\nExpect: 100-continue\r\n\r\n",
            address.run_value().as_str()
        );
        let mut streams = Vec::new();
        for _ in 0..STREAMS {
            let mut socket = TcpStream::connect(authority).await.expect("authenticated connection");
            socket.write_all(request.as_bytes()).await.expect("authenticated headers");
            let mut reply = vec![0; CONTINUE.len()];
            socket.read_exact(&mut reply).await.expect("body admitted");
            assert_eq!(reply, CONTINUE);
            streams.push(socket);
        }
        assert_eq!(streams.len(), STREAMS);
        let mut queued = TcpStream::connect(authority).await.expect("queued connection");
        queued.write_all(request.as_bytes()).await.expect("queued headers");
        let mut slow = Vec::new();
        for _ in 0..=PENDING_HEADERS {
            let mut socket = TcpStream::connect(authority).await.expect("header connection");
            socket.write_all(b"GET /v1/models HTTP/1.1\r\n").await.expect("partial headers");
            slow.push(socket);
        }
        assert!(slow.len() > streams.len());
        let mut byte = [0];
        let evicted = tokio::time::timeout(ADMISSION_TIMEOUT, slow[0].read(&mut byte))
            .await
            .expect("oldest pending header leaves before its own timeout");
        match evicted {
            Ok(length) => assert_eq!(length, 0),
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset),
        }
        assert_eq!(
            queued.try_read(&mut byte).expect_err("authenticated request remains queued").kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(address.refusal().borrow().is_none());
        let mut reply = Vec::new();
        let mut first = streams.pop().expect("active authenticated request");
        first.write_all(b"x").await.expect("finish body");
        first.read_to_end(&mut reply).await.expect("first response");
        let refusal = String::from_utf8(reply).expect("refusal text");
        assert!(["HTTP/1.1 4", "HTTP/1.1 5"].iter().any(|status| refusal.starts_with(status)));
        let mut admitted = vec![0; CONTINUE.len()];
        queued.read_exact(&mut admitted).await.expect("queued request gets released slot");
        assert_eq!(admitted, CONTINUE);
        assert!(calls.load(Ordering::SeqCst) == 0);
        drop(streams);
        let valid = format!(
            "GET /v1/models HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\r\n",
            address.run_value().as_str()
        );
        refused(authority, &valid).await;
        assert!(calls.load(Ordering::SeqCst) > 0);
        drop(slow);
        drop(queued);
        address.close().await.expect("join listener");
    };
    tokio::time::timeout(SOCKET_TIMEOUT, exercise).await.expect("queued requests are served");
}

struct SpendingFixture;

impl Resolver for SpendingFixture {
    fn resolve(&self, _host: &str) -> Result<Vec<std::net::IpAddr>> {
        Ok(vec![std::net::Ipv4Addr::new(8, 8, 8, 8).into()])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(Self)
    }
}

impl keyring::credential::CredentialBuilderApi for SpendingFixture {
    fn build(
        &self,
        _target: Option<&str>,
        _service: &str,
        user: &str,
    ) -> keyring::Result<Box<keyring::credential::Credential>> {
        use keyring::credential::CredentialApi;
        let credential = keyring::mock::MockCredential::default();
        if user == "host-key-spending-fixture" {
            credential.set_secret(b"fixture-secret")?;
        }
        Ok(Box::new(credential))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl providers::egress::HttpTransport for SpendingFixture {
    fn exchange<'a>(
        &'a self,
        _destination: &'a providers::egress::PinnedDestination,
        _request: &'a providers::egress::EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> providers::egress::HttpFuture<'a> {
        Box::pin(async { panic!("spending limit must prevent provider request") })
    }
}

const STREAM_EVENT: &[u8] = b"data: fixture\n\n";

struct StreamingFixture(Arc<tokio::sync::Notify>);

impl providers::egress::HttpTransport for StreamingFixture {
    fn exchange<'a>(
        &'a self,
        _destination: &'a providers::egress::PinnedDestination,
        _request: &'a providers::egress::EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> providers::egress::HttpFuture<'a> {
        Box::pin(async move {
            let (sender, receiver) = tokio::sync::mpsc::channel(1);
            sender.send(Ok(Some(STREAM_EVENT.to_vec()))).await.expect("first event");
            let closed = Arc::clone(&self.0);
            tokio::spawn(async move {
                sender.closed().await;
                closed.notify_one();
            });
            Ok(providers::egress::HttpResponse {
                status: 200,
                location: None,
                body: providers::egress::EgressBody::Streaming(receiver),
            })
        })
    }
}

#[tokio::test]
async fn revoke_ends_a_running_host_key_stream() {
    let exercise = async {
        keyring::set_default_credential_builder(Box::new(SpendingFixture));
        let mut account = account();
        account.credential = AccountCredentialReference::ApiKey {
            handle: "keychain:host-key-spending-fixture".to_owned(),
        };
        let (_root, store) = registered(&account);
        let closed = Arc::new(tokio::sync::Notify::new());
        let gateway = ProviderSessionGateway::configured_with_components(
            store,
            Arc::new(SpendingFixture),
            Arc::new(StreamingFixture(Arc::clone(&closed))),
        );
        let address =
            HostKeyAddress::open(gateway, account.id, AgentRunId::generate().expect("run"))
                .await
                .expect("address");
        let authority = address.base_url().strip_prefix("http://").expect("HTTP");
        let request = format!(
            "GET /v1/models HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\r\n",
            address.run_value().as_str()
        );
        let mut socket = TcpStream::connect(authority).await.expect("stream connection");
        socket.write_all(request.as_bytes()).await.expect("stream request");
        let mut reply = Vec::new();
        let mut byte = [0];
        while !reply.ends_with(STREAM_EVENT) {
            socket.read_exact(&mut byte).await.expect("stream event");
            reply.push(byte[0]);
        }
        assert!(reply.starts_with(b"HTTP/1.1 200 OK\r\n"));
        address.revoke();
        match socket.read_to_end(&mut reply).await {
            Ok(_) => {}
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset),
        }
        closed.notified().await;
        address.close().await.expect("close revoked stream");
    };
    tokio::time::timeout(SOCKET_TIMEOUT, exercise).await.expect("revoked stream ends");
}

#[tokio::test]
async fn unauthenticated_request_preserves_recorded_spending_limit() {
    keyring::set_default_credential_builder(Box::new(SpendingFixture));
    let mut account = account();
    account.tool = AccountToolKind::Codex;
    account.credential = AccountCredentialReference::OpenAiCompatible {
        handle: "keychain:host-key-spending-fixture".to_owned(),
        url: "https://models.example.com".to_owned(),
        model: "fixture-model".to_owned(),
    };
    account.run_limit = Some(1);
    let (root, store) = registered(&account);
    let run_id = AgentRunId::generate().expect("run");
    store
        .insert_agent_run(store::AgentRunRecord {
            run: serde_json::from_value(serde_json::json!({
                "runId": run_id,
                "runGroupId": "fixture",
                "repositoryId": root.path().display().to_string(),
                "kind": "localTask",
                "state": "queued",
                "requiredIsolation": "microVm",
                "attempt": 0,
                "revision": 0,
                "disposition": "none",
                "createdAtMs": 1,
                "updatedAtMs": 1
            }))
            .expect("run"),
            resume_session_id: None,
            source_worktree_path: None,
            task_ref: "fixture".to_owned(),
            input: None,
            worktree_admin_identity: None,
            lease_id: None,
            lease_fence: None,
            owner_instance_id: None,
            ended_at_ms: None,
        })
        .await
        .expect("stored run");
    let address = HostKeyAddress::open(
        ProviderSessionGateway::configured_with_components(
            Arc::clone(&store),
            Arc::new(SpendingFixture),
            Arc::new(SpendingFixture),
        ),
        account.id,
        run_id,
    )
    .await
    .expect("address");
    let authority = address.base_url().strip_prefix("http://").expect("HTTP");
    let body = r#"{"model":"fixture-model","input":"hello","max_output_tokens":1024}"#;
    let request = format!(
        "POST /v1/responses HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{body}",
        address.run_value().as_str(),
        body.len()
    );
    let reply = exchange(authority, &request).await;
    assert!(reply.starts_with(b"HTTP/1.1 429 Too Many Requests\r\n"));
    let reason = address.refusal().borrow().clone().expect("spending limit recorded");
    assert!(matches!(
        reason,
        Error::ModelKeyRefused { reason: shared_errors::ModelKeyRefusal::SpendingLimit }
    ));
    refused(authority, &format!("GET / HTTP/1.1\r\nHost: {authority}\r\n\r\n")).await;
    assert_eq!(
        address.refusal().borrow().as_ref().expect("reason retained").to_string(),
        reason.to_string()
    );
    address.close().await.expect("close");
}
