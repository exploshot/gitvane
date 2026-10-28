#![cfg(unix)]

use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::{
    AccountPool, AgentRunFuture, AgentRunner, LeaseService, MicroVmBackendHandle, ModelAccount,
    RunContext, RunHandle, RunnerLiveness, RunnerStopReport, SystemAccountPoolClock,
    SystemLeaseClock,
};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentRunError, Error, GuestImageProbeFailure, MicroVmRefusal, MicroVmSessionId,
};
use shared_types::AgentCli;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt,
    RunFailure, RunKind, RunState,
};
use shared_types::microvm::{
    GuestArchitecture, GuestExit, SessionDescription, SessionEvent, TeardownReport,
};
use std::ffi::OsString;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{AccountRegistryMutation, NewMicroVmRecord, open_app_sql_store};
use tokio::sync::watch;
use tokio::time::timeout;
use workspace_runtime::agent_run_launch::{
    LOCAL_TASK_PROFILE, RunLaunchConfig, login_shell_directories_in,
};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices, SwitchingAgentRunner};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const HOST_PROGRAM: &str = "/bin/sh";
const HOST_SECRET: &str = "fixture-host-secret";
const HOST_ENVIRONMENT: &str = "GITVANE_TEST_SECRET";
const GUEST_ARGUMENT: &str = "--review";
const GUEST_PROGRAM: &str = "codex";
const GUEST_ENVIRONMENT: &str = "GITVANE_GUEST_MODE";
const UNKNOWN_PROFILE: &str = "unknown";
const WORKERS: usize = 1;
const TASK_REF: &str = "fixture-task";
const EXPECTED_STARTS: usize = 2;
const STOPS_AFTER_PAUSE: usize = 1;
const EXPECTED_STOPS: usize = 2;
const SERVICE_AWAIT_TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_EVENT_SEQUENCE: u64 = 1;
const SUCCESS_GUEST_EXIT_CODE: i32 = 0;
const OUTPUT_EVENT_CAPACITY: usize = 1;
const MODEL_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000098";
const MODEL_ACCOUNT_CAP: usize = 1;
const MODEL_ACCOUNT_TIMESTAMP: i64 = 1;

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
    stops: Arc<AtomicUsize>,
    vm_exited: Arc<AtomicBool>,
    guest_launches: Mutex<Vec<agents::GuestLaunchProfile>>,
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
        self.guest_launches
            .lock()
            .expect("guest launches")
            .push(context.guest_launch.clone().expect("guest launch profile"));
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
fn local_task_profile_derives_from_typed_cli_without_environment() {
    let cases = [(AgentCli::Codex, "codex"), (AgentCli::ClaudeCode, "claude")];
    let population = cases.len();
    assert!(population > 0);
    for (cli, expected_guest) in cases {
        let mut config = RunLaunchConfig::default();
        config
            .ensure_local_task_profile_with_executable(cli, Some(PathBuf::from(HOST_PROGRAM)))
            .expect("derived profile");
        assert!(config.resolve(LOCAL_TASK_PROFILE).is_ok());
        assert_eq!(
            config.resolve_local_task(cli).expect("host profile").profile.executable(),
            Path::new(HOST_PROGRAM)
        );
        assert_eq!(
            config.resolve_guest(LOCAL_TASK_PROFILE).expect("guest profile").program,
            expected_guest
        );
    }
    let mut unavailable = RunLaunchConfig::default();
    assert!(matches!(
        unavailable.ensure_local_task_profile_with_executable(AgentCli::Codex, None),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. })
    ));
    assert!(matches!(
        unavailable.ensure_local_task_profile_with_executable(
            AgentCli::Codex,
            Some(PathBuf::from("relative/codex")),
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    let mut overridden = trusted_profile();
    assert!(overridden.resolve_local_task(AgentCli::Codex).is_ok());
    overridden
        .insert_guest(LOCAL_TASK_PROFILE.to_owned(), "claude".to_owned(), vec![], vec![])
        .expect("developer guest override");
    overridden
        .ensure_local_task_profile_with_executable(AgentCli::Codex, None)
        .expect("override retained");
    assert_eq!(
        overridden.resolve_guest(LOCAL_TASK_PROFILE).expect("guest override").program,
        "claude"
    );
    assert!(matches!(
        overridden.resolve_guest_local_task(AgentCli::Codex),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestProtocol, .. })
    ));
    assert_eq!(
        overridden.resolve_guest_local_task(AgentCli::ClaudeCode).expect("selected guest").program,
        "claude"
    );
}

#[test]
fn local_task_profile_resolves_current_cli_and_propagates_executable_probe_failure() {
    let scratch = tempfile::tempdir().expect("scratch");
    let binaries = scratch.path().join("bin");
    fs::create_dir(&binaries).expect("binaries");
    let cases = [(AgentCli::Codex, "codex"), (AgentCli::ClaudeCode, "claude")];
    let population = cases.len();
    assert!(population > 0);
    for (_, program) in cases {
        let executable = binaries.join(program);
        fs::write(&executable, b"#!/bin/sh\nexit 0\n").expect("executable");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o555)).expect("permissions");
    }
    let config = RunLaunchConfig::default().with_search_paths(vec![binaries]);
    for (cli, program) in cases {
        assert_eq!(
            config
                .resolve_local_task(cli)
                .expect("host profile")
                .profile
                .executable()
                .to_path_buf(),
            scratch.path().join("bin").join(program).canonicalize().expect("canonical CLI")
        );
        assert_eq!(config.resolve_guest_local_task(cli).expect("guest profile").program, program);
    }
    let invalid_path = scratch.path().join("not-a-directory");
    fs::write(&invalid_path, b"file").expect("invalid PATH component");
    let mut invalid = RunLaunchConfig::default();
    assert!(matches!(
        invalid.ensure_local_task_profile_in_paths(AgentCli::Codex, vec![invalid_path.clone()]),
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::LaunchExecutableUnreadable(
                GuestImageProbeFailure::NotADirectory
            ),
            ..
        })
    ));
    let recovered = RunLaunchConfig::default()
        .with_search_paths(vec![invalid_path, scratch.path().join("bin")]);
    assert_eq!(
        recovered
            .resolve_local_task(AgentCli::Codex)
            .expect("later executable")
            .profile
            .executable()
            .to_path_buf(),
        scratch.path().join("bin/codex").canonicalize().expect("canonical CLI")
    );
    let intermediate = scratch.path().join("intermediate");
    fs::create_dir(&intermediate).expect("intermediate directory");
    let non_normal =
        RunLaunchConfig::default().with_search_paths(vec![intermediate.join("..").join("bin")]);
    assert_eq!(
        non_normal
            .resolve_local_task(AgentCli::Codex)
            .expect("normalized executable")
            .profile
            .executable(),
        scratch.path().join("bin/codex").canonicalize().expect("canonical CLI")
    );
}

#[test]
fn login_shell_discovery_propagates_spawn_and_timeout_failures() {
    let scratch = tempfile::tempdir().expect("scratch");
    let shell = scratch.path().join("shell");
    assert_eq!(
        login_shell_directories_in(shell.clone(), scratch.path().to_path_buf(), Vec::new()),
        Err(GuestImageProbeFailure::InvalidInput)
    );
    fs::write(&shell, b"#!/bin/sh\n/bin/sleep 3\n").expect("shell");
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o555)).expect("shell permissions");
    assert_eq!(
        login_shell_directories_in(shell.clone(), scratch.path().join("missing"), Vec::new()),
        Err(GuestImageProbeFailure::Other)
    );
    assert_eq!(
        login_shell_directories_in(shell, scratch.path().to_path_buf(), Vec::new()),
        Err(GuestImageProbeFailure::TimedOut)
    );
}

#[test]
fn login_shell_discovery_ignores_startup_output() {
    let scratch = tempfile::tempdir().expect("scratch");
    let shell = scratch.path().join("shell");
    let first = scratch.path().join("first");
    let second = scratch.path().join("second");
    fs::create_dir(&first).expect("first CLI directory");
    let codex = first.join("codex");
    fs::write(&codex, b"#!/bin/sh\nexit 0\n").expect("installed CLI");
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o555))
        .expect("installed CLI permissions");
    fs::write(
        &shell,
        b"#!/bin/sh\nprintf 'startup stdout'\nprintf 'startup stderr' >&2\nshift\nshift\neval \"$1\"\n",
    )
    .expect("shell");
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o555)).expect("shell permissions");
    let path = std::env::join_paths([&first, &second]).expect("fixture PATH");
    let discovered = login_shell_directories_in(
        shell,
        scratch.path().to_path_buf(),
        vec![(OsString::from("PATH"), path)],
    )
    .expect("shell PATH");
    assert_eq!(discovered.len(), 2);
    assert_eq!(discovered, [first, second]);
    let mut launch = RunLaunchConfig::default();
    launch
        .ensure_local_task_profile_in_paths(AgentCli::Codex, discovered)
        .expect("installed CLI discovered");
    assert_eq!(
        launch.resolve_local_task(AgentCli::Codex).expect("local task CLI").profile.executable(),
        codex.canonicalize().expect("canonical CLI")
    );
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

#[test]
fn guest_image_install_changes_status_without_restarting_services() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let leases = Arc::new(
        LeaseService::new(WORKERS, Arc::new(SystemLeaseClock::default())).expect("leases"),
    );
    let mut launch = trusted_profile();
    launch
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("guest profile");
    let switching = Arc::new(SwitchingAgentRunner::new(None));
    let installed = Arc::new(AtomicBool::new(false));
    let probe_runner = Arc::clone(&switching);
    let probe_installed = Arc::clone(&installed);
    let probe = Arc::new(move || {
        if !probe_installed.load(Ordering::SeqCst) {
            return Ok(Some(MicroVmRefusal::MissingGuestImage));
        }
        probe_runner.attach_micro_vm(Arc::new(FakeVmRunner::default()));
        Ok(None)
    });
    let services = RunServices::new_isolated(
        Arc::new(RepositoryScope::default()),
        store,
        GitScheduler::new(Default::default()).expect("scheduler"),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services")
    .with_switching_micro_vm_runner(switching, probe);
    assert_eq!(
        services.isolation_status_for(RunKind::Reviewer, None).expect("missing image status"),
        (None, Some(MicroVmRefusal::MissingGuestImage))
    );
    installed.store(true, Ordering::SeqCst);
    assert_eq!(
        services.isolation_status_for(RunKind::Reviewer, None).expect("installed image status"),
        (Some(IsolationClass::MicroVm), None)
    );
    assert_eq!(
        services.select_runner(IsolationClass::MicroVm).expect("attached runner").isolation(),
        IsolationClass::MicroVm
    );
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
    assert_eq!(
        runner.guest_launches.lock().expect("guest launches").as_slice(),
        &[agents::GuestLaunchProfile {
            program: GUEST_PROGRAM.to_owned(),
            arguments: vec![GUEST_ARGUMENT.to_owned()],
            environment_names: vec![GUEST_ENVIRONMENT.to_owned()],
        }]
    );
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
    assert_eq!(runner.stops.load(Ordering::SeqCst), STOPS_AFTER_PAUSE);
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
    assert_eq!(runner.stops.load(Ordering::SeqCst), EXPECTED_STOPS);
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
