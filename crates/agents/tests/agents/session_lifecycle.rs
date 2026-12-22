use super::*;
use agents::RunHandle;

#[tokio::test]
async fn cli_exit_requires_clean_eof_after_cleanup() {
    for cleanup_failed in [false, true] {
        let fixture = Fixture::new(None);
        let mut reply = guest_frame(GUEST_ACK);
        reply.extend_from_slice(&guest_frame(CLI_EXIT));
        if cleanup_failed {
            reply.push(0);
        }
        *fixture.doorbell_reply.lock().expect("reply") = reply;
        let (_lease, worktree_handle) = contained_service(&fixture);
        let handle = launch_fixture_cli(&fixture, worktree_handle).await.expect("CLI acknowledged");
        let mut events = handle.take_output().await.expect("run events");
        let terminal = tokio::time::timeout(CONTAINED_WAIT, async {
            loop {
                let event = events.recv().await.expect("session event").expect("event read");
                if let RunnerOutputFrame::Terminal(RunnerLiveness::Exited(
                    RunnerExitEvidence::MicroVm(outcome),
                )) = event
                {
                    break outcome;
                }
            }
        })
        .await
        .expect("terminal deadline");
        if cleanup_failed {
            assert!(matches!(terminal, GuestExit::HostRejected { .. }));
        } else {
            assert!(matches!(terminal, GuestExit::Code { code: 0 }));
        }
        handle.stop_micro_vm().await.expect("stop");
    }
}

#[tokio::test]
async fn cancelled_preflight_discards_guest_gitdir_and_host_marker() {
    let fixture = Fixture::new(Some(Failure::PendingPreflight));
    let gate = LaunchGateRelease(Arc::clone(&fixture.launch_gate));
    let log = Arc::clone(&fixture.log);
    let guest_gitdir = fixture.worktree.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let repository = Repository::open(&fixture.worktree.canonical_path).expect("worktree");
    let marker = repository.path().join("gitvane-microvm-stage-index");
    let task = tokio::spawn(MicroVmSession::start(fixture.spec, fixture.services));
    tokio::time::timeout(CONTAINED_WAIT, async {
        while !log.lock().expect("log").contains(&"artifact") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("blocked preflight");
    assert!(guest_gitdir.is_dir());
    assert!(marker.is_file());
    task.abort();
    assert!(matches!(task.await, Err(error) if error.is_cancelled()));
    gate.release();
    tokio::time::timeout(CONTAINED_WAIT, async {
        while guest_gitdir.exists() || marker.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("preflight cleanup");
}

#[tokio::test]
async fn cli_connection_retries_and_persistent_refusal_is_bounded() {
    const RETRY_TIMEOUT: Duration = Duration::from_secs(35);
    let fixture = Fixture::new(Some(Failure::RetryCli));
    fixture.log.lock().expect("log").push("enable_cli_refusal");
    let (_lease, worktree_handle) = contained_service(&fixture);
    let handle =
        launch_fixture_cli(&fixture, worktree_handle).await.expect("retried CLI connection");
    let attempts =
        fixture.log.lock().expect("log").iter().filter(|entry| **entry == "cli_connect").count();
    assert!(attempts >= 2);
    handle.stop_micro_vm().await.expect("stop");

    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = BackendHandle::from_driver(Box::new(DelayedTaskListener {
        attempts: Arc::clone(&attempts),
        succeed_at: usize::MAX,
    }));
    let (sender, receiver) = std::sync::mpsc::channel();
    let retry = std::thread::spawn(move || {
        let result = agents::microvm::session::connect_worker_stream(&backend, &session_id());
        sender.send(result.map(|_| ())).expect("connection result");
    });
    let result = receiver.recv_timeout(RETRY_TIMEOUT).expect("retry loop deadline");
    retry.join().expect("retry thread");
    assert!(matches!(result, Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })));
    assert!(attempts.load(Ordering::SeqCst) >= 2);
}

async fn launch_fixture_cli(
    fixture: &Fixture,
    worktree_handle: agents::WorktreeHandle,
) -> Result<RunHandle> {
    let cli_layer_path = fixture._root.path().join("codex-layer");
    fs::write(&cli_layer_path, ON_DEMAND_CLI_LAYER_BYTES).expect("codex layer");
    let cli_layer = GuestLayerDisk::new(
        CONTAINED_GUEST_PROGRAM.to_owned(),
        cli_layer_path,
        sha2::Sha256::digest(ON_DEMAND_CLI_LAYER_BYTES).into(),
        ON_DEMAND_CLI_LAYER_BYTES.len() as u64,
    );
    let context = RunContext {
        run_id: fixture.spec.description().run_id,
        attempt: RunAttempt::new(RECOVERY_ATTEMPT),
        account_lease: None,
        egress_account_id: None,
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("task input"),
            Vec::new(),
        )
        .expect("task input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: GuestRunLaunch {
            profile: contained_guest_launch(),
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        },
        lane_launch: None,
        guest_mcp: None,
        environment: None,
        restored_environment_key: None,
    };
    MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts.clone().with_layers(vec![cli_layer]),
        fixture.scratch_root.clone(),
        fixture.limits,
        REVISION,
        fixture.services.clone(),
    )?
    .start(context)
    .await
}
