use super::*;

#[tokio::test]
async fn cli_exit_requires_clean_eof_after_cleanup() {
    let mut checked = 0;
    for cleanup_failed in [false, true] {
        let fixture = Fixture::new(None);
        let (session, mut events) =
            MicroVmSession::start(fixture.spec, fixture.services).await.expect("ready session");
        let mut reply = guest_frame(GUEST_ACK);
        reply.extend_from_slice(&guest_frame(CLI_EXIT));
        if cleanup_failed {
            reply.push(0);
        }
        *fixture.doorbell_reply.lock().expect("reply") = reply;
        session
            .launch_cli_for_test(subscription_command("/bin/codex", &[]))
            .await
            .expect("CLI acknowledged");
        let terminal = tokio::time::timeout(CONTAINED_WAIT, async {
            loop {
                let event = events.recv().await.expect("session event");
                if let SessionEvent::Exited { outcome, .. } = event {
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
        session.stop(STOP_GRACE).await.expect("stop");
        checked += 1;
    }
    assert!(checked > 0);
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
    let cases = [Failure::RetryCli, Failure::RefuseCli];
    let mut checked = 0;
    for failure in cases {
        if failure == Failure::RefuseCli {
            let wait = Duration::from_millis(100);
            let attempts = Arc::new(AtomicUsize::new(0));
            let backend = BackendHandle::from_driver(Box::new(DelayedTaskListener {
                attempts: Arc::clone(&attempts),
                succeed_at: usize::MAX,
            }));
            let (sender, receiver) = std::sync::mpsc::channel();
            let retry = std::thread::spawn(move || {
                let result = agents::microvm::session::connect_worker_stream_with_wait_for_test(
                    &backend,
                    &session_id(),
                    wait,
                );
                let _ = sender.send(result.map(|_| ()));
            });
            let result = receiver.recv_timeout(wait * 3).expect("retry loop deadline");
            retry.join().expect("retry thread");
            assert!(matches!(
                result,
                Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })
            ));
            assert!(attempts.load(Ordering::SeqCst) >= 2);
            checked += 1;
            continue;
        }
        let fixture = Fixture::new(Some(failure));
        let (session, _events) =
            MicroVmSession::start(fixture.spec, fixture.services).await.expect("ready session");
        {
            let mut log = fixture.log.lock().expect("log");
            log.retain(|entry| *entry != "cli_connect");
            log.push("enable_cli_refusal");
        }
        let result = tokio::time::timeout(
            CONTAINED_WAIT,
            session.launch_cli_for_test(subscription_command("/bin/codex", &[])),
        )
        .await
        .expect("bounded CLI connection");
        let attempts = fixture
            .log
            .lock()
            .expect("log")
            .iter()
            .filter(|entry| **entry == "cli_connect")
            .count();
        assert!(attempts >= 2);
        result.expect("retried CLI connection");
        session.stop(STOP_GRACE).await.expect("stop");
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, cases.len());
}

#[test]
fn profile_scans_detect_bare_access_and_refresh_credentials() {
    let root = tempfile::tempdir().expect("artifact fixture");
    let path = root.path().join("artifact");
    let profile =
        br#"{"access_token":"bare-access-credential","refresh_token":"bare-refresh-credential"}"#;
    let needles = profile_credential_values(profile);
    assert_eq!(needles.len(), 2);
    for needle in needles {
        let mut bytes = vec![b'x'; LIVE_PROFILE_SCAN_BYTES - 3];
        bytes.extend_from_slice(&needle);
        fs::write(&path, &bytes).expect("leaked artifact");
        assert!(!live_artifact_contains_bytes(&path, profile));
        assert!(live_artifact_contains_bytes(&path, &needle));
        assert!(bytes.windows(needle.len()).any(|part| part == needle));
    }
}
