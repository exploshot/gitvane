#![cfg(unix)]

use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::{
    AccountPool, AgentRunFuture, AgentRunner, LaneLaunch, LeaseService, MicroVmBackendHandle,
    ModelAccount, RunContext, RunHandle, RunnerLiveness, RunnerStopReport, SystemAccountPoolClock,
    SystemLeaseClock,
};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmSessionId};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt,
    RunFailure, RunKind, RunState,
};
use shared_types::agent_tooling::ModelField;
use shared_types::microvm::{
    GuestArchitecture, GuestExit, SessionDescription, SessionEvent, TeardownReport,
};
use std::ffi::OsString;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{AccountRegistryMutation, NewMicroVmRecord, open_app_sql_store};
use tokio::sync::watch;
use tokio::time::timeout;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const HOST_PROGRAM: &str = "/bin/sh";
const HOST_SECRET: &str = "fixture-host-secret";
const HOST_ENVIRONMENT: &str = "GITVANE_TEST_SECRET";
const GUEST_ARGUMENT: &str = "--review";
const GUEST_PROGRAM: &str = "codex";
const GUEST_EXECUTABLE: &str = "/bin/codex";
const GUEST_ENVIRONMENT: &str = "GITVANE_GUEST_MODE";
const UNKNOWN_PROFILE: &str = "unknown";
const WORKERS: usize = 1;
const TASK_REF: &str = "fixture-task";
const RUN_INSTRUCTIONS: &str = "Run task";
const EXPECTED_STARTS: usize = 2;
const EXPECTED_STOPS: usize = 3;
const SERVICE_AWAIT_TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_EVENT_SEQUENCE: u64 = 1;
const SUCCESS_GUEST_EXIT_CODE: i32 = 0;
const OUTPUT_EVENT_CAPACITY: usize = 1;
const MODEL_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000098";
const MODEL_ACCOUNT_CAP: usize = 1;
const MODEL_ACCOUNT_TIMESTAMP: i64 = 1;
const STARTS_WITHOUT_ACCOUNT: usize = 0;
const STARTS_WITH_FIRST_ACCOUNT: usize = 1;

fn install_model_account(store: Arc<store::SqlStore>) -> (AccountId, String) {
    let id = AccountId::try_from(MODEL_ACCOUNT_ID.to_owned()).expect("account ID");
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    let (_, revision) = store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(AccountProfile {
                id: id.clone(),
                tool: AccountToolKind::Codex,
                label: GUEST_PROGRAM.to_owned(),
                credential: AccountCredentialReference::SubscriptionProfile,
                enabled: true,
                concurrency_cap: MODEL_ACCOUNT_CAP,
                created_at_unix_seconds: MODEL_ACCOUNT_TIMESTAMP,
                updated_at_unix_seconds: MODEL_ACCOUNT_TIMESTAMP,
            }),
        )
        .expect("account added");
    let registry = store.load_configured_account_registry().expect("configured registry");
    AccountPool::new_durable(
        &registry,
        vec![ModelAccount {
            id: id.clone(),
            credential_id: id.clone(),
            tool: AccountToolKind::Codex,
            enabled: true,
            concurrency_cap: MODEL_ACCOUNT_CAP,
            model_families: vec![GUEST_PROGRAM.to_owned()],
        }],
        Arc::new(SystemAccountPoolClock),
        store,
    )
    .expect("durable pool");
    (id, revision)
}

#[derive(Default)]
struct FakeVmRunner {
    starts: AtomicUsize,
    launches: Mutex<Vec<Option<LaneLaunch>>>,
    stops: Arc<AtomicUsize>,
    vm_exited: Arc<AtomicBool>,
}

struct FakeVmHandle {
    session_id: MicroVmSessionId,
    status: watch::Sender<RunnerLiveness>,
    stops: Arc<AtomicUsize>,
    vm_exited: Arc<AtomicBool>,
}

impl MicroVmBackendHandle for FakeVmHandle {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let live = !self.vm_exited.load(Ordering::SeqCst);
        Box::pin(async move { Ok(live) })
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

    fn take_events(
        &self,
    ) -> shared_errors::Result<tokio::sync::mpsc::Receiver<shared_types::microvm::SessionEvent>>
    {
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
        let stops = Arc::clone(&self.stops);
        let status = self.status.clone();
        Box::pin(async move {
            stops.fetch_add(1, Ordering::SeqCst);
            status.send_replace(RunnerLiveness::Fenced);
            Ok(TeardownReport {
                session_id,
                scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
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
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.launches.lock().expect("launches").push(context.lane_launch);
        let stops = Arc::clone(&self.stops);
        let vm_exited = Arc::clone(&self.vm_exited);
        Box::pin(async move {
            let session_id = MicroVmSessionId::try_from(context.run_id.to_hex())?;
            let (status, _) = watch::channel(RunnerLiveness::Alive);
            RunHandle::micro_vm(
                context.run_id,
                context.attempt,
                Box::new(FakeVmHandle { session_id, status, stops, vm_exited }),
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

fn trusted_profile() -> RunLaunchConfig {
    let mut config = RunLaunchConfig::default();
    config
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(HOST_PROGRAM),
            vec![OsString::from(HOST_SECRET)],
            vec![(OsString::from(HOST_ENVIRONMENT), OsString::from(HOST_SECRET))],
        )
        .expect("trusted profile");
    config
}

#[test]
fn guest_profile_has_identifiers_without_host_path_or_secret() {
    let mut config = trusted_profile();
    config
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            vec![GUEST_ARGUMENT.to_owned()],
            vec![GUEST_ENVIRONMENT.to_owned()],
        )
        .expect("guest identifiers");
    let profile = config.resolve_guest(LOCAL_TASK_PROFILE).expect("guest profile");
    assert_eq!(profile.program, GUEST_PROGRAM);
    assert_eq!(profile.arguments, [GUEST_ARGUMENT]);
    assert_eq!(profile.environment_names, [GUEST_ENVIRONMENT]);
    let printed = format!("{profile:?}");
    assert!(!printed.contains(HOST_PROGRAM));
    assert!(!printed.contains(HOST_SECRET));
    assert!(!printed.contains(HOST_ENVIRONMENT));
}

#[test]
fn unknown_and_malformed_guest_profiles_refuse() {
    let mut config = trusted_profile();
    let cases = [
        (UNKNOWN_PROFILE, vec![GUEST_ARGUMENT.to_owned()]),
        (LOCAL_TASK_PROFILE, vec![HOST_PROGRAM.to_owned()]),
        (LOCAL_TASK_PROFILE, vec![format!("--token={HOST_SECRET}")]),
    ];
    let population = cases.len();
    assert!(population > 0);
    assert!(matches!(
        config.insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            "unknown-cli".to_owned(),
            vec![],
            vec![]
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    let mut refused = 0;
    for (name, arguments) in cases {
        if name == UNKNOWN_PROFILE {
            assert!(matches!(
                config.resolve_guest(name),
                Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
            ));
        } else {
            assert!(matches!(
                config.insert_guest(name.to_owned(), GUEST_PROGRAM.to_owned(), arguments, vec![]),
                Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
            ));
        }
        refused += 1;
    }
    assert_eq!(refused, population);
    assert!(matches!(
        config.resolve_guest(LOCAL_TASK_PROFILE),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
}

#[tokio::test]
async fn absent_micro_vm_runner_refuses_without_process_fallback() {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    git2::Repository::init(&path).expect("repository");
    let path = path.canonicalize().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let leases = Arc::new(
        LeaseService::new(WORKERS, Arc::new(SystemLeaseClock::default())).expect("leases"),
    );
    let mut launch = trusted_profile();
    launch.register_local_task_ref(TASK_REF.to_owned()).expect("task ref");
    let services = RunServices::new_isolated(
        scope,
        store,
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services");
    assert!(matches!(
        services.select_runner(IsolationClass::MicroVm),
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
    assert!(matches!(
        services.select_runner(IsolationClass::DirectProcess),
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
    let missing = scratch.path().join("missing-bundle");
    assert!(
        workspace_runtime::agent_run_microvm::MicroVmBundle::locate(&missing, scratch.path())
            .is_err()
    );
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("path UTF-8").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).expect("instructions"), vec![])
            .expect("run input"),
    )
    .expect("request");
    assert!(matches!(
        services.submit(request).await,
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
}

#[tokio::test]
async fn first_account_enables_micro_vm_submission_without_restarting_services() {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    let repository = git2::Repository::init(&path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let path = path.canonicalize().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let leases = Arc::new(
        LeaseService::new(WORKERS, Arc::new(SystemLeaseClock::default())).expect("leases"),
    );
    let mut launch = trusted_profile();
    launch.register_local_task_ref(TASK_REF.to_owned()).expect("task ref");
    launch
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            vec![GUEST_ARGUMENT.to_owned()],
            vec![GUEST_ENVIRONMENT.to_owned()],
        )
        .expect("guest profile");
    let runner = Arc::new(FakeVmRunner::default());
    let runner_trait: Arc<dyn AgentRunner> = runner.clone();
    let profile_root = scratch.path().join("model-profiles");
    let services = RunServices::new_isolated_no_accounts(
        scope,
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_runner_for_test(runner_trait)
    .with_durable_account_lanes(profile_root.clone());
    timeout(SERVICE_AWAIT_TIMEOUT, services.reconcile())
        .await
        .expect("reconcile timeout")
        .expect("reconcile");
    let request = || {
        AgentRunRequest::new(
            AgentRunId::generate().expect("run ID"),
            path.to_str().expect("path UTF-8").to_owned(),
            RunKind::LocalTask,
            TASK_REF.to_owned(),
            IsolationClass::MicroVm,
            AgentRunInput::new(
                BoundedText::new(RUN_INSTRUCTIONS.to_owned()).expect("instructions"),
                vec![],
            )
            .expect("run input")
            .with_provider_model(ModelField::new(GUEST_PROGRAM.to_owned()).expect("model")),
        )
        .expect("request")
    };
    assert!(matches!(
        services.submit(request()).await,
        Err(Error::AgentRun { reason: AgentRunError::PoolNoAccounts })
    ));
    assert_eq!(runner.starts.load(Ordering::SeqCst), STARTS_WITHOUT_ACCOUNT);
    let (account_id, _) = install_model_account(Arc::clone(&store));
    let registry = store.load_configured_account_registry().expect("configured registry");
    assert_eq!(registry.accounts().len(), STARTS_WITH_FIRST_ACCOUNT);
    let profile = registry
        .accounts()
        .iter()
        .find(|profile| profile.id == account_id)
        .expect("first account profile");
    let profile_directory = profile_root.join(profile.directory_name());
    fs::create_dir_all(&profile_directory).expect("profile directory");
    assert!(store.load_model_account_pool_state().expect("pool state").is_some());
    let started = timeout(SERVICE_AWAIT_TIMEOUT, services.submit(request()))
        .await
        .expect("start VM timeout")
        .expect("start VM");
    assert_eq!(started.state, RunState::Running);
    assert_eq!(started.actual_isolation, Some(IsolationClass::MicroVm));
    assert_eq!(runner.starts.load(Ordering::SeqCst), STARTS_WITH_FIRST_ACCOUNT);
    {
        let launches = runner.launches.lock().expect("launches");
        assert_eq!(launches.len(), STARTS_WITH_FIRST_ACCOUNT);
        let Some(LaneLaunch::Subscription(command)) = launches[0].as_ref() else {
            panic!("subscription launch");
        };
        assert_eq!(command.program, GUEST_EXECUTABLE);
        assert_eq!(command.stdin.as_slice(), RUN_INSTRUCTIONS.as_bytes());
        assert!(!command.environment.is_empty());
        assert!(command.environment.iter().any(|(_, value)| {
            value.as_str() == profile_directory.to_str().expect("profile directory UTF-8")
        }));
        assert!(command.environment.iter().any(|(_, value)| value.as_str() == account_id.as_str()));
    }
    timeout(SERVICE_AWAIT_TIMEOUT, services.cancel(started.run_id, started.revision))
        .await
        .expect("cancel VM timeout")
        .expect("cancel VM");
}

#[tokio::test]
async fn fake_micro_vm_starts_resumes_and_cancels() {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    let repository = git2::Repository::init(&path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let path = path.canonicalize().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let (account_id, revision) = install_model_account(Arc::clone(&store));
    let leases = Arc::new(
        LeaseService::new(WORKERS, Arc::new(SystemLeaseClock::default())).expect("leases"),
    );
    let mut launch = trusted_profile();
    launch.register_local_task_ref(TASK_REF.to_owned()).expect("task ref");
    launch
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            vec![GUEST_ARGUMENT.to_owned()],
            vec![GUEST_ENVIRONMENT.to_owned()],
        )
        .expect("guest profile");
    let runner = Arc::new(FakeVmRunner::default());
    let runner_trait: Arc<dyn AgentRunner> = runner.clone();
    let services = RunServices::new(
        scope,
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_runner_for_test(runner_trait);
    assert_eq!(
        services.select_runner(IsolationClass::MicroVm).expect("VM runner").isolation(),
        IsolationClass::MicroVm
    );
    timeout(SERVICE_AWAIT_TIMEOUT, services.reconcile())
        .await
        .expect("reconcile timeout")
        .expect("reconcile");
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("path UTF-8").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).expect("instructions"), vec![])
            .expect("run input"),
    )
    .expect("request");
    let started = timeout(SERVICE_AWAIT_TIMEOUT, services.submit(request))
        .await
        .expect("start VM timeout")
        .expect("start VM");
    assert_eq!(started.state, RunState::Running);
    assert_eq!(started.actual_isolation, Some(IsolationClass::MicroVm));
    assert!(matches!(
        services.get_session_description(started.run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } })
    ));
    let description = SessionDescription::new(
        started.run_id,
        IsolationClass::MicroVm,
        GuestArchitecture::X86_64,
        "a".repeat(64),
    )
    .expect("description");
    const BASE_BYTES: &[u8] = b"fixture base";
    const SCRATCH_BYTES: u64 = 4096;
    const SUPERBLOCK_OFFSET: u64 = 1024;
    const BLOCK_COUNT_OFFSET: u64 = 4;
    const FREE_COUNT_OFFSET: u64 = 12;
    const BLOCK_SIZE_OFFSET: u64 = 24;
    const MAGIC_OFFSET: u64 = 56;
    const EXPECTED_USED_BYTES: u64 = 2048;
    let base_path = scratch.path().join("base.img");
    fs::write(&base_path, BASE_BYTES).expect("base image");
    fs::set_permissions(&base_path, fs::Permissions::from_mode(0o444)).expect("base permissions");
    let scratch_root = ScratchRoot::new(scratch.path().to_path_buf()).expect("scratch root");
    let layer = ScratchLayer::create(
        &description.session_id,
        &scratch_root,
        &BaseImage::new(base_path, Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("layer");
    let mut disk = layer.scratch_device().file().try_clone().expect("scratch disk");
    disk.seek(SeekFrom::Start(SUPERBLOCK_OFFSET + BLOCK_COUNT_OFFSET)).expect("blocks");
    disk.write_all(&4_u32.to_le_bytes()).expect("blocks");
    disk.seek(SeekFrom::Start(SUPERBLOCK_OFFSET + FREE_COUNT_OFFSET)).expect("free blocks");
    disk.write_all(&2_u32.to_le_bytes()).expect("free blocks");
    disk.seek(SeekFrom::Start(SUPERBLOCK_OFFSET + BLOCK_SIZE_OFFSET)).expect("block size");
    disk.write_all(&0_u32.to_le_bytes()).expect("block size");
    disk.seek(SeekFrom::Start(SUPERBLOCK_OFFSET + MAGIC_OFFSET)).expect("magic");
    disk.write_all(&[0x53, 0xef]).expect("magic");
    store
        .record_microvm_preparing(NewMicroVmRecord {
            session: description.clone(),
            run_fence: 1,
            sidecar_digest: None,
            process_identity: HOST_SECRET.to_owned(),
            scratch_path: layer.scratch_path().to_str().expect("host path").to_owned(),
            worktree_identity: "fixture-worktree".to_owned(),
            user_layer: None,
        })
        .await
        .expect("record session");
    let returned = services.get_session_description(started.run_id).await.expect("session");
    assert_eq!(returned, description.clone().with_scratch_used_bytes(Some(EXPECTED_USED_BYTES)));
    store
        .transition_microvm_state(
            description.session_id.clone(),
            shared_types::microvm::MicroVmState::Preparing,
            shared_types::microvm::MicroVmState::Booting,
        )
        .await
        .expect("booting session");
    store
        .transition_microvm_state(
            description.session_id.clone(),
            shared_types::microvm::MicroVmState::Booting,
            shared_types::microvm::MicroVmState::Ready,
        )
        .await
        .expect("ready session");
    assert_eq!(
        services.get_session_description(started.run_id).await.expect("live ready session").state,
        shared_types::microvm::MicroVmState::Ready
    );
    runner.vm_exited.store(true, Ordering::SeqCst);
    assert!(layer.scratch_path().is_file());
    assert!(matches!(
        services.get_session_description(started.run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } })
    ));
    runner.vm_exited.store(false, Ordering::SeqCst);
    let serialized = serde_json::to_string(&returned).expect("serialized session");
    assert!(!serialized.contains(HOST_SECRET));
    assert!(!serialized.contains(scratch.path().to_str().expect("host path")));
    let paused = timeout(SERVICE_AWAIT_TIMEOUT, services.pause(started.run_id, started.revision))
        .await
        .expect("pause VM timeout")
        .expect("pause VM");
    assert_eq!(paused.state, RunState::Paused);
    timeout(SERVICE_AWAIT_TIMEOUT, services.read_validated_output(paused.run_id))
        .await
        .expect("paused output timeout")
        .expect("paused output");
    let resumed = timeout(SERVICE_AWAIT_TIMEOUT, services.resume(paused.run_id, paused.revision))
        .await
        .expect("resume VM timeout")
        .expect("resume VM");
    assert_eq!(resumed.state, RunState::Running);
    let cancelled =
        timeout(SERVICE_AWAIT_TIMEOUT, services.cancel(resumed.run_id, resumed.revision))
            .await
            .expect("cancel VM timeout")
            .expect("cancel VM");
    assert_eq!(cancelled.state, RunState::Cancelled);
    assert!(layer.scratch_path().is_file());
    assert!(matches!(
        services.get_session_description(cancelled.run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } })
    ));
    let scratch_path = layer.scratch_path();
    assert!(layer.discard().expect("discard").is_empty());
    assert!(matches!(
        services.get_session_description(started.run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } })
    ));
    fs::create_dir_all(&scratch_path).expect("unreadable scratch path");
    assert!(matches!(
        services.get_session_description(started.run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } })
    ));
    assert_eq!(runner.starts.load(Ordering::SeqCst), EXPECTED_STARTS);
    assert_eq!(runner.stops.load(Ordering::SeqCst), EXPECTED_STOPS);
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Remove(account_id))
        .expect("remove last account");
    assert!(store.load_model_account_pool_state().expect("pool state").is_none());
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("path UTF-8").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).expect("instructions"), vec![])
            .expect("run input"),
    )
    .expect("request");
    let refused_run_id = request.run_id;
    assert!(matches!(
        services.submit(request).await,
        Err(Error::AgentRun { reason: AgentRunError::PoolNoAccounts })
    ));
    let refused = services.get(refused_run_id).await.expect("settled refusal");
    assert_eq!(refused.state, RunState::Failed);
    assert_eq!(refused.failure, Some(RunFailure::Admission));
    assert_eq!(runner.starts.load(Ordering::SeqCst), EXPECTED_STARTS);
}
