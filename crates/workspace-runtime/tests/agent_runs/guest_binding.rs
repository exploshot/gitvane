use super::run_guards::{guest_runner, stored};
use super::*;
use agents::microvm::backend::{
    BackendDriver, BackendHandle, GuestExitFuture, GuestLayerDisk, ShareBinding, VmStream,
};
use agents::microvm::overlay::ScratchLayer;
use agents::microvm::protocol::{
    GuestFrame, GuestHandshake, HOST_NONCE_BYTES, MountIdentity, PROTOCOL_VERSION,
};
use agents::microvm::session::{
    GatewayEgressRequest, GatewayFuture, GuestTransport, ResourceLimits, SessionBackend,
    SessionGateway, SessionServices, SessionSpec, SqlSessionRecords, SystemSessionClock,
};
use agents::microvm::share::WorktreeShare;
use agents::{AccountPool, AccountPreference, ModelAccount, SystemAccountPoolClock};
use sha2::{Digest, Sha256};
use shared_errors::{MicroVmSessionId, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::{RunAttempt, RunState};
use shared_types::agent_tooling::ModelField;
use shared_types::microvm::{GuestExit, SessionDescription, TeardownReport};
use std::sync::Mutex;
use std::time::Duration;
use store::{AccountRegistryMutation, MicroVmRecord};
use workspace_runtime::agent_run_accounts::model_family;

const PINNED_ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
const OTHER_ACCOUNT: &str = "00000000-0000-0000-0000-000000000002";
const PROVIDER_MODEL: &str = "claude-test-model";
const BASE_DISK: &[u8] = b"b";
const BASE_DISK_MODE: u32 = 0o444;
const GUEST_VCPUS: u8 = 2;
const GUEST_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const GUEST_SCRATCH_BYTES: u64 = 4096;
const GUEST_OUTPUT_BYTES: u64 = 64 * 1024;
const GUEST_RUNTIME: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
enum HostCall {
    Launch,
    Issue(Option<AccountId>),
}

#[derive(Default)]
struct RecordingHost(Mutex<Vec<HostCall>>);

impl RecordingHost {
    fn record(&self, call: HostCall) {
        self.0.lock().expect("host calls").push(call);
    }
}

fn refused<T>() -> Result<T> {
    Err(Error::AgentRun { reason: AgentRunError::Persistence })
}

struct ProcessGuest(Mutex<std::process::Child>);

impl Drop for ProcessGuest {
    fn drop(&mut self) {
        let child = self.0.get_mut().expect("guest process");
        if child.try_wait().expect("guest status").is_none() {
            child.kill().expect("stop guest");
        }
        child.wait().expect("reap guest");
    }
}

impl BackendDriver for ProcessGuest {
    fn stop(&self, _grace: Duration) -> Result<GuestExit> {
        let mut child = self.0.lock().expect("guest process");
        if child.try_wait().expect("guest status").is_none() {
            child.kill().expect("stop guest");
        }
        child.wait().expect("reap guest");
        Ok(GuestExit::Code { code: 0 })
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async {
            loop {
                let status =
                    self.0.lock().expect("guest process").try_wait().expect("guest status");
                if let Some(status) = status {
                    return Ok(GuestExit::Code { code: status.code().unwrap_or(1) });
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    }

    fn probe_liveness(&self) -> Result<bool> {
        Ok(self.0.lock().expect("guest process").try_wait().expect("guest status").is_none())
    }

    fn connect_vsock(&self, _port: u32) -> Result<Box<dyn VmStream>> {
        refused()
    }

    fn share_binding(&self) -> ShareBinding {
        ShareBinding::HeldDescriptor
    }
}

impl SessionBackend for RecordingHost {
    fn verify_artifacts(&self, _spec: &SessionSpec) -> Result<()> {
        Ok(())
    }

    fn verify_host(&self, _spec: &SessionSpec) -> Result<()> {
        Ok(())
    }

    fn verify_sandbox(&self, _spec: &SessionSpec) -> Result<()> {
        Ok(())
    }

    fn launch(
        &self,
        _spec: &mut SessionSpec,
        _share: &WorktreeShare,
        _scratch: &ScratchLayer,
    ) -> Result<BackendHandle> {
        self.record(HostCall::Launch);
        let child = std::process::Command::new("/bin/sh")
            .args(["-c", "exec sleep 60"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("guest process");
        Ok(BackendHandle::from_driver(Box::new(ProcessGuest(Mutex::new(child)))))
    }

    fn recover(&self, _record: &MicroVmRecord, _attempt: RunAttempt) -> Result<TeardownReport> {
        refused()
    }
}

impl SessionGateway for RecordingHost {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        self.record(HostCall::Issue(account_id.cloned()));
        refused()
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        _request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async { refused() })
    }
}

impl GuestTransport for RecordingHost {
    fn handshake(
        &self,
        _backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        _mount: &MountIdentity,
    ) -> Result<GuestHandshake> {
        Ok(GuestHandshake {
            version: PROTOCOL_VERSION,
            session_id: description.session_id.clone(),
            nonce: nonce.to_vec(),
            manifest_digest: description.guest_manifest_sha256().to_owned(),
            mount_root: None,
        })
    }

    fn send(&self, _frame: GuestFrame) -> Result<()> {
        refused()
    }

    fn exchange(&self, _frame: GuestFrame) -> Result<GuestFrame> {
        refused()
    }

    fn exchange_bounded(&self, _frame: GuestFrame, _timeout: Duration) -> Result<GuestFrame> {
        refused()
    }

    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        Box::pin(async { refused() })
    }

    fn close_stdin(&self, _sequence: u64) -> Result<()> {
        Ok(())
    }

    fn close(&self, _id: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }

    fn open_mcp(&self, _backend: &BackendHandle, _hello: &[u8]) -> Result<Box<dyn VmStream>> {
        refused()
    }

    fn start_egress(
        &self,
        _backend: &BackendHandle,
        _session: &MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _capability: &[u8],
    ) -> Result<()> {
        refused()
    }
}

fn account_id(value: &str) -> AccountId {
    AccountId::try_from(value.to_owned()).expect("account ID")
}

fn seed_accounts_with_swapped_credentials(fixture: &Fixture) {
    let accounts = [(PINNED_ACCOUNT, OTHER_ACCOUNT), (OTHER_ACCOUNT, PINNED_ACCOUNT)];
    for (id, _) in accounts {
        let (_, revision) =
            fixture.store.load_configured_account_registry_revision().expect("registry revision");
        let profile = AccountProfile {
            id: account_id(id),
            tool: AccountToolKind::ClaudeCode,
            label: id.to_owned(),
            credential: AccountCredentialReference::SubscriptionProfile,
            enabled: true,
            concurrency_cap: 1,
            key_account_use: KeyAccountUse::Unasked,
            run_limit: None,
            created_at_unix_seconds: 1,
            updated_at_unix_seconds: 1,
        };
        fixture
            .store
            .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(profile))
            .expect("registered account");
    }
    let models = accounts.map(|(id, credential_id)| ModelAccount {
        id: account_id(id),
        credential_id: account_id(credential_id),
        tool: AccountToolKind::ClaudeCode,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec![model_family(AccountToolKind::ClaudeCode).to_owned()],
        preference: AccountPreference::Included,
    });
    let registry = fixture.store.load_configured_account_registry().expect("account registry");
    {
        let (_, revision) = (Arc::clone(&fixture.store))
            .load_configured_account_registry_revision()
            .expect("registry revision");
        AccountPool::new_durable_at_revision(
            &registry,
            models.into(),
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&fixture.store),
            revision,
        )
        .map(|pool| pool.expect("current registry"))
    }
    .expect("durable pool");
}

async fn guest_fixture() -> (Fixture, RunServices, Arc<RecordingHost>) {
    let fixture =
        fixture_with_launch(RunLaunchConfig::default().with_installed_guest_image()).await;
    seed_accounts_with_swapped_credentials(&fixture);
    let base = fixture._scratch.path().canonicalize().expect("scratch root").join("base");
    std::fs::write(&base, BASE_DISK).expect("base disk");
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(BASE_DISK_MODE))
        .expect("read-only base disk");
    let digest: [u8; 32] = Sha256::digest(BASE_DISK).into();
    let host = Arc::new(RecordingHost::default());
    let credentials = fixture.services.injected_credentials();
    let runner = guest_runner(
        &fixture,
        digest,
        ResourceLimits::new(
            GUEST_VCPUS,
            GUEST_MEMORY_BYTES,
            GUEST_SCRATCH_BYTES,
            GUEST_OUTPUT_BYTES,
            GUEST_RUNTIME,
        )
        .expect("resource limits"),
        SessionServices::new(
            Arc::clone(&host) as Arc<dyn SessionBackend>,
            Arc::new(SqlSessionRecords::new(Arc::clone(&fixture.store))),
            Arc::clone(&host) as Arc<dyn SessionGateway>,
            Arc::clone(&host) as Arc<dyn GuestTransport>,
            Arc::new(SystemSessionClock),
        ),
    )
    .with_selected_cli_profile(Arc::new(move |run_id, _| {
        let profile = credentials.get(run_id);
        Box::pin(async move {
            profile?.ok_or(Error::AgentRun { reason: AgentRunError::AccountCredentialUnavailable })
        })
    }))
    .with_layer_loader(Arc::new(move |name: &str| {
        let layer =
            GuestLayerDisk::new(name.to_owned(), base.clone(), digest, BASE_DISK.len() as u64);
        Box::pin(async move { Ok(layer) })
            as Pin<Box<dyn Future<Output = Result<GuestLayerDisk>> + Send>>
    }));
    let services = fixture.services.clone().with_micro_vm_runner(Arc::new(runner));
    (fixture, services, host)
}

fn pinned_request(fixture: &Fixture) -> AgentRunRequest {
    let mut request = request(&fixture.path);
    request.input = request
        .input
        .clone()
        .with_provider_model(ModelField::new(PROVIDER_MODEL.to_owned()).expect("model"))
        .with_account_pin(account_id(PINNED_ACCOUNT));
    request
}

#[tokio::test]
async fn guest_egress_is_bound_to_the_credential_of_the_leased_account() {
    let (fixture, services, host) = guest_fixture().await;
    let request = pinned_request(&fixture);
    let run_id = request.run_id;
    let submitted = services.submit(request).await;
    assert_eq!(
        *host.0.lock().expect("host calls"),
        [HostCall::Launch, HostCall::Issue(Some(account_id(OTHER_ACCOUNT)))],
        "{submitted:?}"
    );
    assert!(matches!(submitted, Err(Error::AgentRun { reason: AgentRunError::Persistence })));
    assert_eq!(stored(&fixture, run_id).await.run.state, RunState::Failed);
}

#[tokio::test]
async fn local_task_with_an_active_server_is_denied_before_a_guest_starts() {
    let (fixture, services, host) = guest_fixture().await;
    store_guest_mcp_configuration_with_definition(
        &fixture,
        McpPolicy { default_decision: McpDecision::Deny, entries: Vec::new() },
        &[GitVaneTool::RepositoryStatus],
        McpServerDefinition {
            id: ACTIVATED_SERVER_ID.to_owned(),
            transport: McpServerTransport::GuestStdio,
            executable: ACTIVATED_SERVER_EXECUTABLE.to_owned(),
            args: Vec::new(),
            env_refs: Vec::new(),
            workdir: None,
        },
    )
    .await;
    let request = pinned_request(&fixture);
    let run_id = request.run_id;
    let submitted = services.submit(request).await;
    assert!(
        matches!(submitted, Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })),
        "{submitted:?}"
    );
    assert!(host.0.lock().expect("host calls").is_empty());
    assert_eq!(stored(&fixture, run_id).await.run.state, RunState::Failed);
}

#[tokio::test]
async fn injected_submission_marks_the_run_and_rejects_reuse_or_a_mismatched_cli() {
    use agents::microvm::session::SelectedCliProfile;
    use shared_types::AgentCli;

    let (fixture, services, host) = guest_fixture().await;
    let credential =
        |cli: &str| SelectedCliProfile::new(cli.to_owned(), b"private fixture".to_vec()).unwrap();
    let mut request = pinned_request(&fixture);
    request.input = request.input.with_selected_cli(AgentCli::ClaudeCode);
    let run_id = request.run_id;
    let error = services
        .submit_external_admitted_with_credential(request.clone(), Some(credential("codex")))
        .await
        .expect_err("mismatched CLI refused before insertion");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::AccountCredentialUnavailable }
    ));
    assert!(!services.injected_credentials().holds(run_id).unwrap());
    assert!(matches!(
        fixture.store.get_agent_run(run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })
    ));
    let admitted = services
        .submit_external_admitted_with_credential(request.clone(), Some(credential("claude")))
        .await
        .expect("injected admission");
    assert_eq!(admitted.state, RunState::Queued);
    assert!(fixture.store.agent_run_injected(run_id).await.unwrap());
    let error = services
        .submit_external_admitted_with_credential(request, Some(credential("claude")))
        .await
        .expect_err("run ID cannot replace credentials");
    assert!(matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: shared_errors::InvalidRequestSite::RunRequestMismatch
            }
        }
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if stored(&fixture, run_id).await.run.state == RunState::Failed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("dispatch reaches gateway refusal");
    assert_eq!(*host.0.lock().unwrap(), [HostCall::Launch, HostCall::Issue(None)]);
    assert!(!services.injected_credentials().holds(run_id).unwrap());
}
