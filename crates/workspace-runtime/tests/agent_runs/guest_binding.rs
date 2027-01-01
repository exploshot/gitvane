use super::flow_local_tasks::{
    admit_cleanup_execution, apply_transition, queued_record, seed_queued_run,
    seed_queued_run_with_input,
};
use super::run_guards::{guest_runner, hold_run_lease_as, stored};
use super::*;
use agents::microvm::backend::{
    ACCOUNT_DISK_BYTES, BackendDriver, BackendHandle, GuestExitFuture, GuestLayerDisk,
    ShareBinding, VmStream,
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
use agents::{
    AccountPool, AccountPreference, ModelAccount, PoolAdmission, PoolPackage, RunTransition,
    SystemAccountPoolClock,
};
use sha2::{Digest, Sha256};
use shared_errors::{MicroVmSessionId, Result};
use shared_types::AgentCli;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::{RunAttempt, RunFailure, RunState};
use shared_types::agent_tooling::ModelField;
use shared_types::flow::FlowNodeRunRole;
use shared_types::microvm::{GuestExit, SessionDescription, TeardownReport};
use std::any::Any;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::account_disk::{AccountDisk, FIRST_SIGN_IN};
use store::{AccountRegistryMutation, MicroVmRecord};
use workspace_runtime::agent_run_accounts::model_family;
use workspace_runtime::repository_lease_admin::inspect_live_run_repository_lease;
use workspace_runtime::repository_leases::RepositoryLocalLeasePermit;

pub(super) const PINNED_ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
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

pub(super) fn seed_accounts(fixture: &Fixture, tool: AccountToolKind, accounts: &[(&str, &str)]) {
    for (id, _) in accounts.iter().copied() {
        let (_, revision) =
            fixture.store.load_configured_account_registry_revision().expect("registry revision");
        let profile = AccountProfile {
            id: account_id(id),
            tool,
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
    let models = accounts.iter().map(|(id, credential_id)| ModelAccount {
        id: account_id(id),
        credential_id: account_id(credential_id),
        tool,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec![model_family(tool).to_owned()],
        preference: AccountPreference::Included,
    });
    let registry = fixture.store.load_configured_account_registry().expect("account registry");
    {
        let (_, revision) = (Arc::clone(&fixture.store))
            .load_configured_account_registry_revision()
            .expect("registry revision");
        AccountPool::new_durable_at_revision(
            &registry,
            models.collect(),
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&fixture.store),
            revision,
        )
        .map(|pool| pool.expect("current registry"))
    }
    .expect("durable pool");
}

async fn guest_fixture() -> (Fixture, RunServices, Arc<RecordingHost>) {
    let swapped = [(PINNED_ACCOUNT, OTHER_ACCOUNT), (OTHER_ACCOUNT, PINNED_ACCOUNT)];
    guest_fixture_with(reconciled_guest().await, AccountToolKind::ClaudeCode, &swapped, None, None)
}

pub(super) async fn startable_guest() -> (Fixture, RunServices) {
    let accounts = [(PINNED_ACCOUNT, PINNED_ACCOUNT)];
    let fixture = reconciled_guest().await;
    let (fixture, services, _) =
        guest_fixture_with(fixture, AccountToolKind::ClaudeCode, &accounts, None, None);
    (fixture, services)
}

type BaseViewHold = dyn Fn() -> Result<Arc<dyn Any + Send + Sync>> + Send + Sync;

fn guest_launch() -> RunLaunchConfig {
    RunLaunchConfig::default().with_installed_guest_image()
}

async fn reconciled_guest() -> Fixture {
    fixture_with_launch(guest_launch()).await
}

fn guest_fixture_with(
    fixture: Fixture,
    tool: AccountToolKind,
    accounts: &[(&str, &str)],
    stalled_loads: Option<Arc<AtomicUsize>>,
    base_view: Option<Arc<BaseViewHold>>,
) -> (Fixture, RunServices, Arc<RecordingHost>) {
    seed_accounts(&fixture, tool, accounts);
    let base = fixture._scratch.path().canonicalize().expect("scratch root").join("base");
    std::fs::write(&base, BASE_DISK).expect("base disk");
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(BASE_DISK_MODE))
        .expect("read-only base disk");
    let digest: [u8; 32] = Sha256::digest(BASE_DISK).into();
    let host = Arc::new(RecordingHost::default());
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
    .with_layer_loader(Arc::new(move |name: &str| {
        let layer =
            GuestLayerDisk::new(name.to_owned(), base.clone(), digest, BASE_DISK.len() as u64);
        let stalled_loads = stalled_loads.clone();
        Box::pin(async move {
            if let Some(loads) = stalled_loads {
                loads.fetch_add(1, Ordering::SeqCst);
                std::future::pending::<()>().await;
            }
            Ok(layer)
        }) as Pin<Box<dyn Future<Output = Result<GuestLayerDisk>> + Send>>
    }));
    let runner = match base_view {
        Some(hold) => runner.with_base_view_lease_loader(hold),
        None => runner,
    };
    let services = fixture.services.clone().with_micro_vm_runner(Arc::new(runner));
    (fixture, services, host)
}

struct SignInFixture {
    fixture: Fixture,
    services: RunServices,
    host: Arc<RecordingHost>,
    profile: PathBuf,
    tool: AccountToolKind,
}

impl SignInFixture {
    async fn new(tool: AccountToolKind) -> Self {
        Self::with_loads(tool, None).await
    }

    async fn with_loads(tool: AccountToolKind, stalled_loads: Option<Arc<AtomicUsize>>) -> Self {
        Self::on(reconciled_guest().await, tool, stalled_loads)
    }

    fn on(
        fixture: Fixture,
        tool: AccountToolKind,
        stalled_loads: Option<Arc<AtomicUsize>>,
    ) -> Self {
        let accounts = [(PINNED_ACCOUNT, PINNED_ACCOUNT)];
        let (fixture, services, host) =
            guest_fixture_with(fixture, tool, &accounts, stalled_loads, None);
        let root =
            fixture._scratch.path().canonicalize().expect("scratch root").join("model-profiles");
        let registry = fixture.store.load_configured_account_registry().expect("accounts");
        let profile = root.join(registry.accounts()[0].directory_name());
        std::fs::create_dir_all(&profile).expect("profile folder");
        let services = services.with_durable_account_lanes(root);
        Self { fixture, services, host, profile, tool }
    }

    fn sign_in(&self) -> AccountDisk {
        let disk = AccountDisk::lease(&self.profile, self.tool, FIRST_SIGN_IN, ACCOUNT_DISK_BYTES)
            .expect("account disk");
        disk.record_sign_in().expect("sign-in recorded");
        disk
    }

    fn free_disk(&self) -> Result<AccountDisk> {
        AccountDisk::lease_free(
            &self.profile,
            &account_id(PINNED_ACCOUNT),
            self.tool,
            ACCOUNT_DISK_BYTES,
        )
    }
}

#[tokio::test]
async fn a_run_without_a_sign_in_says_so_before_a_machine_starts() {
    let setup = SignInFixture::new(AccountToolKind::Codex).await;
    let request = pinned_request(&setup.fixture);
    let run_id = request.run_id;
    let submitted = setup.services.submit(request).await;
    assert!(
        matches!(
            submitted,
            Err(Error::AgentRun { reason: AgentRunError::VmSignInRequired { .. } })
        ),
        "{submitted:?}"
    );
    let run = stored(&setup.fixture, run_id).await.run;
    assert_eq!(run.state, RunState::Failed);
    assert_eq!(run.failure, Some(RunFailure::SubscriptionRefreshFailed));
    assert!(setup.host.0.lock().expect("host calls").is_empty());
}

#[tokio::test]
async fn a_run_started_before_startup_reconciliation_is_stored() {
    let fixture = unreconciled_fixture(guest_launch(), DEFAULT_RUN_CAPACITY);
    let setup = SignInFixture::on(fixture, AccountToolKind::Codex, None);
    let request = pinned_request(&setup.fixture);
    let run_id = request.run_id;
    let submitted = setup.services.submit(request).await;
    assert!(
        matches!(
            submitted,
            Err(Error::AgentRun { reason: AgentRunError::VmSignInRequired { .. } })
        ),
        "{submitted:?}"
    );
    assert_eq!(stored(&setup.fixture, run_id).await.run.state, RunState::Failed);
}

#[tokio::test]
async fn a_run_waits_for_the_only_sign_in_and_gives_it_back_when_it_ends() {
    let setup = SignInFixture::new(AccountToolKind::Codex).await;
    let earlier_step = setup.sign_in();
    let request = pinned_request(&setup.fixture);
    let run_id = request.run_id;
    let waiting = setup.services.submit(request).await.expect("waiting run");
    assert_eq!(waiting.state, RunState::Queued);
    assert!(setup.host.0.lock().expect("host calls").is_empty());

    drop(earlier_step);
    tokio::time::timeout(Duration::from_secs(30), async {
        while stored(&setup.fixture, run_id).await.run.state != RunState::Failed
            || setup.free_disk().is_err()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the run started and gave its sign-in back");
    assert_eq!(
        *setup.host.0.lock().expect("host calls"),
        [HostCall::Launch, HostCall::Issue(Some(account_id(PINNED_ACCOUNT)))]
    );
}

#[tokio::test]
async fn a_run_whose_program_cannot_be_fetched_ends() {
    let setup = SignInFixture::new(AccountToolKind::ClaudeCode).await;
    drop(setup.sign_in());
    let request = pinned_request(&setup.fixture);
    let run_id = request.run_id;
    setup.services.submit(request).await.expect("run waiting for the program");
    tokio::time::timeout(Duration::from_secs(30), async {
        while stored(&setup.fixture, run_id).await.run.state != RunState::Failed {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the failed download ended the run");
    let run = stored(&setup.fixture, run_id).await.run;
    assert!(matches!(run.failure, Some(RunFailure::Validation { .. })), "{:?}", run.failure);
    assert!(setup.host.0.lock().expect("host calls").is_empty());
    assert!(setup.free_disk().is_ok());
}

#[tokio::test]
async fn another_run_is_submitted_and_cancelled_while_the_program_is_fetched() {
    let loads = Arc::new(AtomicUsize::new(0));
    let setup =
        SignInFixture::with_loads(AccountToolKind::ClaudeCode, Some(Arc::clone(&loads))).await;
    drop(setup.sign_in());
    tokio::time::timeout(Duration::from_secs(30), async {
        let first = setup.services.submit(pinned_request(&setup.fixture)).await.expect("first run");
        while loads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let second =
            setup.services.submit(pinned_request(&setup.fixture)).await.expect("second run");
        assert_eq!(second.state, RunState::Queued);
        let current = stored(&setup.fixture, second.run_id).await.run;
        let cancelled = setup
            .services
            .cancel(current.run_id, current.revision)
            .await
            .expect("cancelled second run");
        assert_eq!(cancelled.state, RunState::Cancelled);
        assert_eq!(stored(&setup.fixture, first.run_id).await.run.state, RunState::Queued);
    })
    .await
    .expect("the download blocks nothing");
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert!(setup.host.0.lock().expect("host calls").is_empty());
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
async fn the_sign_in_of_an_ended_run_is_free_for_the_next_run() {
    let (fixture, services, host) = guest_fixture().await;
    let services = services.with_owned_command_runs();
    let path = fixture.path.to_str().expect("path UTF-8");
    let queued = seed_queued_run(&fixture, path, RunKind::LocalTask, "ended task").await;
    let ended = apply_transition(&fixture.store, &queued, &RunTransition::Cancelled).await;
    let pool =
        AccountPool::load_existing(Arc::clone(&fixture.store), Arc::new(SystemAccountPoolClock))
            .expect("account pool")
            .expect("configured pool");
    let family = model_family(AccountToolKind::ClaudeCode).to_owned();
    let package =
        PoolPackage::new(ended.run.run_id, family, Some(account_id(PINNED_ACCOUNT)), true)
            .expect("package");
    assert!(matches!(pool.acquire(&package), Ok(PoolAdmission::Leased(_))));

    let request = pinned_request(&fixture);
    let run_id = request.run_id;
    let submitted = services.submit(request).await;

    assert!(!host.0.lock().expect("host calls").is_empty(), "{submitted:?}");
    assert_ne!(stored(&fixture, run_id).await.run.state, RunState::Queued);
}

#[tokio::test]
async fn a_run_left_queued_by_a_closed_app_starts_when_the_next_app_lists_it() {
    let (fixture, services, _host) = guest_fixture().await;
    let path = fixture.path.to_str().expect("path UTF-8");
    let input = Some(pinned_request(&fixture).input);
    let queued =
        seed_queued_run_with_input(&fixture, path, RunKind::LocalTask, "left task", input).await;
    hold_as_waiting(&fixture, queued.run.run_id).release().expect("closed first app");
    let restarted = services.with_owned_command_runs();

    restarted.overview(None).await.expect("listed runs");

    tokio::time::timeout(Duration::from_secs(10), async {
        while stored(&fixture, queued.run.run_id).await.run.state == RunState::Queued {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the queued run is dispatched");
}

#[tokio::test]
async fn an_abandoned_run_of_a_flow_ends_and_never_starts() {
    let (fixture, services, host) = guest_fixture().await;
    let path = fixture.path.to_str().expect("path UTF-8");
    let input = Some(pinned_request(&fixture).input);
    let queued =
        seed_queued_run_with_input(&fixture, path, RunKind::LocalTask, "flow task", input).await;
    let run_id = queued.run.run_id;
    let flow = admit_cleanup_execution(
        &fixture,
        path,
        "abandoned-flow",
        "plan",
        run_id,
        FlowNodeRunRole::Planner,
        None,
    )
    .await;
    let _resumed = fixture
        .store
        .try_lock_flow_execution_driver(&flow.id)
        .expect("driver lock")
        .expect("a resumed flow");
    hold_as_waiting(&fixture, run_id).release().expect("closed first app");

    services.with_owned_command_runs().overview(None).await.expect("listed runs");

    ends_as_left_behind(&fixture, run_id).await;
    assert!(host.0.lock().expect("host calls").is_empty());
}

#[tokio::test]
async fn a_run_waiting_for_a_sign_in_keeps_its_queued_claim_after_a_pass() {
    let (fixture, services, _host) = guest_fixture().await;
    let services = services.with_owned_command_runs();
    services.has_running_work(true).await.expect("no further queue passes");
    let path = fixture.path.to_str().expect("path UTF-8");
    let busy = seed_queued_run(&fixture, path, RunKind::LocalTask, "busy task").await;
    let pool =
        AccountPool::load_existing(Arc::clone(&fixture.store), Arc::new(SystemAccountPoolClock))
            .expect("account pool")
            .expect("configured pool");
    let family = model_family(AccountToolKind::ClaudeCode).to_owned();
    let package = PoolPackage::new(busy.run.run_id, family, Some(account_id(PINNED_ACCOUNT)), true)
        .expect("package");
    assert!(matches!(pool.acquire(&package), Ok(PoolAdmission::Leased(_))));
    let request = pinned_request(&fixture);
    let run_id = request.run_id;

    let run = services.submit_announced(request, |_| {}).await.expect("waiting run");

    assert_eq!(run.state, RunState::Queued);
    let admission = Arc::new(fixture.scope.admit(&fixture.path).expect("admission"));
    let claim = inspect_live_run_repository_lease(Arc::clone(&fixture.scope), admission, run_id)
        .expect("run folder")
        .expect("held claim");
    assert_eq!(claim.owner, format!("agent-queued-{run_id}"));
}

#[tokio::test]
async fn a_run_waiting_for_a_sign_in_starts_as_soon_as_the_account_is_free() {
    let (fixture, services, host) = guest_fixture().await;
    let services = services.with_owned_command_runs();
    let path = fixture.path.to_str().expect("path UTF-8");
    let busy = seed_queued_run(&fixture, path, RunKind::LocalTask, "busy task").await;
    let pool =
        AccountPool::load_existing(Arc::clone(&fixture.store), Arc::new(SystemAccountPoolClock))
            .expect("account pool")
            .expect("configured pool");
    let family = model_family(AccountToolKind::ClaudeCode).to_owned();
    let package = PoolPackage::new(busy.run.run_id, family, Some(account_id(PINNED_ACCOUNT)), true)
        .expect("package");
    let Ok(PoolAdmission::Leased(lease)) = pool.acquire(&package) else {
        panic!("the account is free");
    };
    services.submit(pinned_request(&fixture)).await.expect("waiting run");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(host.0.lock().expect("host calls").is_empty());

    pool.release(&lease).expect("released account");

    tokio::time::timeout(Duration::from_millis(1500), async {
        while host.0.lock().expect("host calls").is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the waiting run starts at once");
}

fn hold_as_waiting(fixture: &Fixture, run_id: AgentRunId) -> RepositoryLocalLeasePermit {
    let owner = format!("agent-queued-{run_id}");
    hold_run_lease_as(&fixture.scope, &fixture.path, run_id, &owner)
}

async fn waiting_antigravity_run(fixture: &Fixture) -> store::AgentRunRecord {
    let path = fixture.path.to_str().expect("path UTF-8");
    let input = pinned_request(fixture).input.with_selected_cli(AgentCli::Antigravity);
    seed_queued_run_with_input(fixture, path, RunKind::LocalTask, "waiting task", Some(input)).await
}

async fn ends_as_left_behind(fixture: &Fixture, run_id: AgentRunId) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while stored(fixture, run_id).await.run.failure != Some(RunFailure::AppClosed) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the waiting run is ended");
}

#[tokio::test]
async fn a_waiting_run_ends_only_after_the_app_that_holds_it_is_gone() {
    let (fixture, services, _host) = guest_fixture().await;
    let queued = waiting_antigravity_run(&fixture).await;
    let run_id = queued.run.run_id;
    let second = services.with_owned_command_runs();
    let first = hold_as_waiting(&fixture, run_id);

    second.overview(None).await.expect("held by a living app");
    second.reconcile().await.expect("held by a living app");
    assert!(!second.permits_run(run_id).expect("own runs"));
    assert_eq!(stored(&fixture, run_id).await.run, queued.run);

    first.release().expect("closed first app");
    second.overview(None).await.expect("left by a closed app");
    ends_as_left_behind(&fixture, run_id).await;
}

#[tokio::test]
async fn a_run_without_an_owner_queued_before_this_process_is_taken_over() {
    let (fixture, services, _host) = guest_fixture().await;
    let run_id = waiting_antigravity_run(&fixture).await.run.run_id;
    let second = services.with_owned_command_runs();
    let _other = living_peer(&fixture);

    second.overview(None).await.expect("queued by an older run of GitVane");
    ends_as_left_behind(&fixture, run_id).await;
}

fn living_peer(fixture: &Fixture) -> std::fs::File {
    let peers = fixture.store.database_path().with_extension("peers");
    std::fs::create_dir_all(&peers).expect("peers");
    std::fs::write(peers.join("1.json"), b"{}").expect("peer record");
    let other = std::fs::File::create(peers.join("1.lock")).expect("peer lock");
    rustix::fs::flock(&other, rustix::fs::FlockOperation::LockShared).expect("living peer");
    other
}

#[tokio::test]
async fn a_run_nobody_held_is_taken_over_only_without_another_process() {
    let (fixture, services, _host) = guest_fixture().await;
    let path = fixture.path.to_str().expect("path UTF-8");
    let input = pinned_request(&fixture).input.with_selected_cli(AgentCli::Antigravity);
    let mut queued = queued_record(&fixture, path, RunKind::LocalTask, "waiting task", Some(input));
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    let now = i64::try_from(elapsed.as_millis()).expect("milliseconds");
    (queued.run.created_at_ms, queued.run.updated_at_ms) = (now, now);
    fixture.store.insert_agent_run(queued.clone()).await.expect("queued run");
    let run_id = queued.run.run_id;
    let second = services.with_owned_command_runs();
    let other = living_peer(&fixture);

    second.overview(None).await.expect("another process is running");
    assert_eq!(stored(&fixture, run_id).await.run, queued.run);

    drop(other);
    second.overview(None).await.expect("no other process");
    ends_as_left_behind(&fixture, run_id).await;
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
async fn a_cancel_during_preparation_ends_the_run_without_starting_a_machine() {
    let (entered, preparing) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    let hold: Arc<BaseViewHold> = Arc::new(move || {
        let _ = entered.send(());
        let _ = released.lock().expect("release gate").recv();
        Ok(Arc::new(()) as Arc<dyn Any + Send + Sync>)
    });
    let accounts = [(PINNED_ACCOUNT, PINNED_ACCOUNT)];
    let (fixture, services, host) = guest_fixture_with(
        reconciled_guest().await,
        AccountToolKind::ClaudeCode,
        &accounts,
        None,
        Some(hold),
    );
    let request = pinned_request(&fixture);
    let run_id = request.run_id;
    let submitter = services.clone();
    let submission = tokio::spawn(async move { submitter.submit(request).await });
    tokio::task::spawn_blocking(move || preparing.recv_timeout(Duration::from_secs(30)))
        .await
        .expect("preparation watcher")
        .expect("preparation reached");
    let current = stored(&fixture, run_id).await.run;
    let cancelled =
        tokio::time::timeout(Duration::from_secs(10), services.cancel(run_id, current.revision))
            .await;
    drop(release);
    let submitted = submission.await.expect("submission");
    let cancelled = cancelled.expect("the cancel does not wait for the preparation");
    assert_eq!(cancelled.expect("cancel").state, RunState::Cancelling);
    assert_eq!(submitted.expect("submitted run").state, RunState::Cancelled);
    assert_eq!(stored(&fixture, run_id).await.run.state, RunState::Cancelled);
    assert!(host.0.lock().expect("host calls").is_empty());
    assert!(!agent_root(&fixture.path).join(run_id.to_hex()).join("checkout").exists());
}
