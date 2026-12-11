#![cfg(unix)]

use agents::microvm::session::McpHostChannel;
use agents::{
    AgentRunFuture, AgentRunner, LaneLaunch, LeaseService, MicroVmBackendHandle, RunContext,
    RunHandle, RunnerLiveness, RunnerStopReport, SystemLeaseClock,
};
use gitvane_core::agent_run_setup::{RunServiceIntegrations, initialize_run_services};
use gitvane_core::model_providers::{self, model_provider_profile_root};
use shared_errors::{AgentRunError, Error, MicroVmSessionId, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt, RunKind,
    RunState,
};
use shared_types::agent_tooling::{AgentRole, ModelField, RunToolGrant};
use shared_types::microvm::{GuestExit, ScratchUsage, SessionEvent, TeardownReport};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{AccountRegistryMutation, SqlStore, open_app_sql_store};
use tokio::sync::watch;
use tokio::time::timeout;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const HOST_PROGRAM: &str = "/bin/sh";
const GUEST_PROGRAM: &str = "codex";
const GUEST_EXECUTABLE: &str = "/bin/codex";
const TASK_REF: &str = "ngg-2047-task";
const RUN_INSTRUCTIONS: &str = "Run task";
const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000002047";
const ACCOUNT_CONCURRENCY: usize = 1;
const ACCOUNT_TIMESTAMP: i64 = 1;
const STARTS_WITHOUT_ACCOUNT: usize = 0;
const STARTS_WITH_FIRST_ACCOUNT: usize = 1;
const OS_SANDBOX_STARTS: usize = 1;
const SERVICE_AWAIT_TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_EVENT_SEQUENCE: u64 = 1;
const OUTPUT_EVENT_CAPACITY: usize = 1;
const SUCCESS_GUEST_EXIT_CODE: i32 = 0;

struct TestMcpHost;

impl RunMcpHost for TestMcpHost {
    fn register<'a>(
        &'a self,
        _grant: RunToolGrant,
        _role: AgentRole,
        _repository_identity: String,
        _effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn serve<'a>(
        &'a self,
        _channel: McpHostChannel,
        _grant: RunToolGrant,
        _effective: EffectiveConfiguration,
        _relay_exited: Arc<shared_types::agent_runtime::RelayExitSignal>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Default)]
struct FakeVmRunner {
    launches: Mutex<Vec<Option<LaneLaunch>>>,
}

struct FakeVmHandle {
    session_id: MicroVmSessionId,
    status: watch::Sender<RunnerLiveness>,
}

impl MicroVmBackendHandle for FakeVmHandle {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        Box::pin(async { Ok(true) })
    }

    fn session_id(&self) -> MicroVmSessionId {
        self.session_id.clone()
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn take_events(&self) -> Result<tokio::sync::mpsc::Receiver<SessionEvent>> {
        let (sender, receiver) = tokio::sync::mpsc::channel(OUTPUT_EVENT_CAPACITY);
        sender
            .try_send(SessionEvent::Exited {
                sequence: OUTPUT_EVENT_SEQUENCE,
                outcome: GuestExit::Code { code: SUCCESS_GUEST_EXIT_CODE },
            })
            .expect("fake VM terminal output");
        Ok(receiver)
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let session_id = self.session_id.clone();
        let status = self.status.clone();
        Box::pin(async move {
            status.send_replace(RunnerLiveness::Fenced);
            Ok(TeardownReport {
                session_id,
                scratch_usage: ScratchUsage::NotMeasured,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }
}

impl AgentRunner for FakeVmRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        self.launches.lock().expect("launches").push(context.lane_launch);
        Box::pin(async move {
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            RunHandle::micro_vm(
                context.run_id,
                context.attempt,
                Box::new(FakeVmHandle { session_id, status }),
            )
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

type SandboxStart = (Option<ModelField>, bool, bool);

#[derive(Default)]
struct RecordingSandboxRunner {
    starts: Mutex<Vec<SandboxStart>>,
}

impl AgentRunner for RecordingSandboxRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::OsSandbox
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        self.starts.lock().expect("sandbox starts").push((
            context.input.provider_model().cloned(),
            context.lane_launch.is_some(),
            context.account_lease.is_some(),
        ));
        let run_id = context.run_id;
        Box::pin(async move {
            Err(Error::AgentRun { reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() } })
        })
    }

    fn inspect(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        Box::pin(async { Ok(RunnerLiveness::Unknown) })
    }

    fn stop(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        Box::pin(async { Err(Error::AgentRun { reason: AgentRunError::Persistence }) })
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

struct ZeroAccountStartup {
    _data: tempfile::TempDir,
    data_dir: PathBuf,
    repository: PathBuf,
    store: Arc<SqlStore>,
    services: RunServices,
}

fn committed_repository(root: &Path) -> PathBuf {
    let path = root.join("repository");
    let repository = git2::Repository::init(&path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    path.canonicalize().expect("repository path")
}

fn local_task_launch() -> RunLaunchConfig {
    let mut launch = RunLaunchConfig::default();
    launch
        .insert(LOCAL_TASK_PROFILE.to_owned(), PathBuf::from(HOST_PROGRAM), Vec::new(), Vec::new())
        .expect("host profile");
    launch
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("guest profile");
    launch.register_local_task_ref(TASK_REF.to_owned()).expect("task ref");
    launch
}

async fn zero_account_startup(runner: Arc<dyn AgentRunner>) -> ZeroAccountStartup {
    let data = tempfile::tempdir().expect("data directory");
    let data_dir = data.path().to_path_buf();
    let repository = committed_repository(&data_dir);
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository).expect("repository identity"),
            &repository,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(&data_dir).expect("sql store"));
    assert!(store.load_configured_account_registry().expect("registry").accounts().is_empty());
    let (services, _) = initialize_run_services(
        Arc::clone(&store),
        &data_dir,
        Ok(None),
        scope,
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(
            LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock)).expect("leases"),
        ),
        RunServiceIntegrations {
            mcp_host: Arc::new(TestMcpHost),
            bus: None,
            isolation_probe: None,
        },
    )
    .expect("desktop run services");
    let Ok(mut services) = Arc::try_unwrap(services) else {
        panic!("desktop startup returns uniquely owned run services");
    };
    services.set_micro_vm_refusal(None);
    let services = services.with_runner_for_test(runner).with_launch_for_test(local_task_launch());
    assert_eq!(
        services.lane_profile_root_for_test(),
        Some(model_provider_profile_root(&data_dir).as_path())
    );
    assert!(services.lane_dispatcher_for_test().is_none());
    timeout(SERVICE_AWAIT_TIMEOUT, services.reconcile())
        .await
        .expect("reconcile timeout")
        .expect("reconcile");
    ZeroAccountStartup { _data: data, data_dir, repository, store, services }
}

fn local_task(
    repository: &Path,
    isolation: IsolationClass,
    model: Option<&str>,
) -> AgentRunRequest {
    let input = AgentRunInput::new(
        BoundedText::new(RUN_INSTRUCTIONS.to_owned()).expect("instructions"),
        Vec::new(),
    )
    .expect("run input");
    let input = match model {
        Some(model) => input.with_provider_model(ModelField::new(model.to_owned()).expect("model")),
        None => input,
    };
    AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        repository.to_str().expect("repository UTF-8").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        isolation,
        input,
    )
    .expect("request")
}

fn add_first_account(store: &Arc<SqlStore>, data_dir: &Path) -> AccountProfile {
    let profile = AccountProfile {
        id: AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account ID"),
        tool: AccountToolKind::Codex,
        label: GUEST_PROGRAM.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: ACCOUNT_CONCURRENCY,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    };
    std::fs::create_dir_all(model_provider_profile_root(data_dir).join(profile.directory_name()))
        .expect("profile directory");
    let (_, revision) = store.load_configured_account_registry_revision().expect("revision");
    model_providers::mutate(
        Arc::clone(store),
        &model_provider_profile_root(data_dir),
        revision,
        AccountRegistryMutation::Add(profile.clone()),
    )
    .expect("first account added");
    profile
}

#[tokio::test]
async fn desktop_zero_account_startup_accepts_micro_vm_runs_after_the_first_account() {
    let runner = Arc::new(FakeVmRunner::default());
    let startup = zero_account_startup(runner.clone()).await;
    let ZeroAccountStartup { data_dir, repository, store, services, .. } = &startup;
    assert!(matches!(
        services.submit(local_task(repository, IsolationClass::MicroVm, Some(GUEST_PROGRAM))).await,
        Err(Error::AgentRun { reason: AgentRunError::PoolNoAccounts })
    ));
    assert_eq!(runner.launches.lock().expect("launches").len(), STARTS_WITHOUT_ACCOUNT);
    let profile = add_first_account(store, data_dir);
    let registry = store.load_configured_account_registry().expect("configured registry");
    assert_eq!(registry.accounts().len(), STARTS_WITH_FIRST_ACCOUNT);
    assert!(store.load_model_account_pool_state().expect("pool state").is_some());
    let profile_directory = model_provider_profile_root(data_dir).join(profile.directory_name());
    let started = timeout(
        SERVICE_AWAIT_TIMEOUT,
        services.submit(local_task(repository, IsolationClass::MicroVm, Some(GUEST_PROGRAM))),
    )
    .await
    .expect("start VM timeout")
    .expect("start VM");
    assert_eq!(started.state, RunState::Running);
    assert_eq!(started.actual_isolation, Some(IsolationClass::MicroVm));
    {
        let launches = runner.launches.lock().expect("launches");
        assert_eq!(launches.len(), STARTS_WITH_FIRST_ACCOUNT);
        let Some(LaneLaunch::Subscription(command)) = launches[0].as_ref() else {
            panic!("subscription launch");
        };
        assert_eq!(command.program, GUEST_EXECUTABLE);
        let guest_input: AgentRunInput =
            serde_json::from_slice(&command.stdin).expect("complete guest input");
        assert_eq!(guest_input.instructions().as_str(), RUN_INSTRUCTIONS);
        assert!(!command.environment.is_empty());
        assert!(command.environment.iter().any(|(_, value)| {
            value.as_str() == profile_directory.to_str().expect("profile directory UTF-8")
        }));
        assert!(command.environment.iter().any(|(_, value)| value.as_str() == profile.id.as_str()));
    }
    timeout(SERVICE_AWAIT_TIMEOUT, services.cancel(started.run_id, started.revision))
        .await
        .expect("cancel VM timeout")
        .expect("cancel VM");
}

#[tokio::test]
async fn desktop_zero_account_startup_keeps_os_sandbox_runs_model_free() {
    let runner = Arc::new(RecordingSandboxRunner::default());
    let startup = zero_account_startup(runner.clone()).await;
    let ZeroAccountStartup { repository, store, services, .. } = &startup;
    let metadata = git_engine::repository_metadata(repository.to_str().expect("repository UTF-8"))
        .expect("repository metadata");
    workspace_runtime::repository_settings::execute(
        store.as_ref(),
        metadata.common(),
        shared_types::repository_settings::RepositorySettingsOperation::SetOsSandboxAgentsEnabled(
            true,
        ),
    )
    .expect("enable OS sandbox");
    let request = local_task(repository, IsolationClass::OsSandbox, None);
    let run_id = request.run_id;
    let submitted = timeout(SERVICE_AWAIT_TIMEOUT, services.submit(request))
        .await
        .expect("OS sandbox submit timeout");
    assert!(!matches!(submitted, Err(Error::AgentRun { reason: AgentRunError::ModelRequired })));
    let stored = store.get_agent_run(run_id).await.expect("run admitted");
    assert_eq!(stored.run.required_isolation, IsolationClass::OsSandbox);
    assert!(stored.input.as_ref().expect("stored input").provider_model().is_none());
    let starts = runner.starts.lock().expect("sandbox starts");
    assert_eq!(starts.len(), OS_SANDBOX_STARTS);
    assert_eq!(starts[0], (None, false, false));
}
