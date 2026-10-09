use crate::common;

use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    PREVIEW_OID_BYTES, PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand,
    PreviewComparisonIdentities, PreviewComparisonIdentityOutcome, PreviewComparisonOutcome,
    PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization, PreviewPhase,
    PreviewProposal, PreviewProposalLayer, PreviewReadiness, PreviewSessionOutcome,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PORT: u16 = 3000;
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_VM_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";
const ENDPOINT: &str = "http://127.0.0.1:43174";
const STOP_REQUEST_DEADLINE: Duration = Duration::from_secs(3);
const STOP_REQUEST_POLL: Duration = Duration::from_millis(20);
const STOP_RETRY_SETTLE_DELAY: Duration = Duration::from_millis(200);
const EXPECTED_TWO_VM_MEMORY_BUDGET_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const COMPARISON_GUARD_GENERATION: u64 = 1;

fn identity(repository: &Path, revision: &str) -> PreviewIdentity {
    let common = git_engine::repository_identity(repository.to_str().expect("repository path"))
        .expect("git directory");
    PreviewIdentity {
        repository_identity: RepositoryIdentity::from_directory(&common)
            .expect("repository identity")
            .as_str()
            .to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "request".to_owned(),
        revision: revision.to_owned(),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: ".".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["start".to_owned()] },
        readiness: PreviewReadiness { port: PORT, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: false, interaction: false },
        requirements: Vec::new(),
    }
}

fn run(data: &Path, repository: &Path, args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .arg("preview")
        .args(args)
        .output()
        .expect("gv preview");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("exit code"),
        serde_json::from_slice(&output.stdout).expect("JSON"),
    )
}

fn encoded(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("JSON argument")
}

fn recorded_vm(
    data: &Path,
    repository: &Path,
    revision: &str,
) -> (store::SqlStore, PreviewIdentity, std::path::PathBuf, u64) {
    recorded_vm_with_id(data, repository, revision, VM_SESSION_ID)
}

fn recorded_vm_with_id(
    data: &Path,
    repository: &Path,
    revision: &str,
    vm_session_id: &str,
) -> (store::SqlStore, PreviewIdentity, std::path::PathBuf, u64) {
    let store = store::open_app_sql_store(data).expect("store");
    let identity = identity(repository, revision);
    let proposal = proposal();
    store
        .put_preview_layers(
            identity.clone(),
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Repository,
                proposal: proposal.clone(),
            }],
            proposal.clone(),
        )
        .expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorization");
    let session = store.begin_preview_session(identity.clone()).expect("session");
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Starting,
            None,
            None,
            false,
        )
        .expect("starting");
    let scratch_root = data.join("preview-scratch");
    std::fs::create_dir(&scratch_root).expect("scratch root");
    std::fs::set_permissions(&scratch_root, std::fs::Permissions::from_mode(0o700))
        .expect("scratch permissions");
    let share = scratch_root.join(format!("gitvane-preview-{vm_session_id}"));
    std::fs::create_dir(&share).expect("share");
    std::fs::set_permissions(&share, std::fs::Permissions::from_mode(0o700))
        .expect("share permissions");
    std::fs::write(share.join("index.html"), b"owned preview").expect("share file");
    store
        .record_preview_vm(
            identity.clone(),
            session.generation,
            vm_session_id.to_owned(),
            share.to_str().expect("share path").to_owned(),
            scratch_root
                .join(vm_session_id)
                .join("scratch.raw")
                .to_str()
                .expect("scratch path")
                .to_owned(),
        )
        .expect("VM record");
    (store, identity, share, session.generation)
}

#[test]
fn preview_stop_recovers_durable_vm_record_from_another_process() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let before = store.list_preview_recovery_vms().expect("ownership before");
    assert_eq!(before.len(), 1);
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_eq!(code, 0, "{stopped}");
    assert_eq!(stopped["result"]["value"]["phase"], "stopped");
    assert!(!share.exists());
    let after = store.list_preview_recovery_vms().expect("ownership after");
    assert_eq!(after.len(), 0);
    let durable = store.get_preview_session(identity).expect("session").expect("record");
    assert_eq!(durable.generation, generation);
    assert_eq!(durable.phase, PreviewPhase::Stopped);
}

#[test]
fn preview_stop_reclaims_stale_process_owner() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    store.clear_preview_vm(identity.clone(), generation).expect("clear VM record");
    std::fs::remove_dir_all(share).expect("remove share");
    let current = agents::current_process_identity_json().expect("identity");
    let mut stale: Value = serde_json::from_str(&current).expect("identity JSON");
    stale["boot_id"] = json!("previous-boot");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, encoded(&stale))
            .expect("claim stale owner")
    );
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_eq!(code, 0, "{stopped}");
    assert_eq!(stopped["result"]["value"]["phase"], "stopped");
    let durable =
        store.get_durable_preview_session(identity).expect("durable session").expect("record");
    assert!(durable.owner_process_identity.is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn preview_stop_recovers_stale_macos_vm_after_owner_exit() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let current = agents::current_process_identity_json().expect("identity");
    let mut stale: Value = serde_json::from_str(&current).expect("identity JSON");
    stale["boot_id"] = json!("previous-boot");
    assert!(
        store
            .claim_preview_session_owner(identity, generation, None, encoded(&stale))
            .expect("claim stale owner")
    );
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_eq!(code, 0, "{stopped}");
    assert_eq!(stopped["result"]["value"]["phase"], "stopped");
    assert!(!share.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn preview_stop_refuses_stale_linux_vm_without_process_proof() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let current = agents::current_process_identity_json().expect("identity");
    let mut stale: Value = serde_json::from_str(&current).expect("identity JSON");
    stale["boot_id"] = json!("previous-boot");
    assert!(
        store
            .claim_preview_session_owner(identity, generation, None, encoded(&stale))
            .expect("claim stale owner")
    );
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_ne!(code, 0);
    assert_eq!(stopped["result"], json!({"kind":"unavailable","value":"workspace"}));
    assert!(share.exists());
}

#[test]
fn preview_stop_times_out_when_live_owner_cannot_service_request() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("identity");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim owner")
    );
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_ne!(code, 0);
    assert_eq!(stopped["result"], json!({"kind":"unavailable","value":"guest"}));
    assert!(share.exists());
    let records = store.list_preview_recovery_vms().expect("ownership");
    assert_eq!(records.len(), 1);
    assert!(
        store
            .get_durable_preview_session(identity.clone())
            .expect("request")
            .expect("record")
            .stop_requested
    );
    assert_eq!(
        store.get_preview_session(identity).expect("session").expect("record").phase,
        PreviewPhase::Starting
    );
}

#[test]
fn preview_stop_waits_for_live_owner_to_settle_the_session() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("identity");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim")
    );
    let data_path = data.path().to_path_buf();
    let worker = std::thread::spawn(move || {
        let store = store::open_peer_sql_store(&data_path).expect("owner store");
        let deadline = Instant::now() + STOP_REQUEST_DEADLINE;
        loop {
            let requested = store
                .get_durable_preview_session(identity.clone())
                .expect("read")
                .expect("record")
                .stop_requested;
            if requested {
                store.clear_preview_vm(identity.clone(), generation).expect("clear VM");
                store
                    .advance_preview_session(
                        identity.clone(),
                        generation,
                        PreviewPhase::Stopping,
                        None,
                        Some(shared_types::preview::PreviewStopReason::Cancelled),
                        false,
                    )
                    .expect("stopping");
                store
                    .advance_preview_session(
                        identity,
                        generation,
                        PreviewPhase::Stopped,
                        None,
                        Some(shared_types::preview::PreviewStopReason::Cancelled),
                        false,
                    )
                    .expect("stopped");
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(STOP_REQUEST_POLL);
        }
    });
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert!(worker.join().expect("owner worker"));
    assert_eq!(code, 0, "{stopped}");
    assert_eq!(stopped["result"]["value"]["phase"], "stopped");
}

#[test]
fn preview_stop_waits_for_failed_cleanup_retry_to_settle() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("identity");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim")
    );
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Failed,
            Some(shared_types::preview::PreviewFailure::Cleanup),
            Some(shared_types::preview::PreviewStopReason::CleanupFailed),
            true,
        )
        .expect("failed cleanup");
    let data_path = data.path().to_path_buf();
    let worker = std::thread::spawn(move || {
        let store = store::open_peer_sql_store(&data_path).expect("owner store");
        let deadline = Instant::now() + STOP_REQUEST_DEADLINE;
        loop {
            let requested = store
                .get_durable_preview_session(identity.clone())
                .expect("read")
                .expect("record")
                .stop_requested;
            if requested {
                std::thread::sleep(STOP_RETRY_SETTLE_DELAY);
                store
                    .advance_preview_session(
                        identity.clone(),
                        generation,
                        PreviewPhase::Stopping,
                        None,
                        Some(shared_types::preview::PreviewStopReason::Cancelled),
                        false,
                    )
                    .expect("stopping");
                store.clear_preview_vm(identity.clone(), generation).expect("clear VM");
                store
                    .advance_preview_session(
                        identity,
                        generation,
                        PreviewPhase::Stopped,
                        None,
                        Some(shared_types::preview::PreviewStopReason::Cancelled),
                        false,
                    )
                    .expect("stopped");
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(STOP_REQUEST_POLL);
        }
    });
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert!(worker.join().expect("owner worker"));
    assert_eq!(code, 0, "{stopped}");
    assert_eq!(stopped["result"]["value"]["phase"], "stopped");
    assert!(stopped["result"]["value"]["failure"].is_null());
    let settled = store
        .get_durable_preview_session_by_id(VM_SESSION_ID.to_owned())
        .expect("settled session")
        .expect("record");
    assert!(gitvane_cli::commands::preview::foreground_session_complete(&settled.session));
}

#[test]
fn preview_stop_reports_failed_cleanup_retry_with_nonzero_exit() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("identity");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim")
    );
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Failed,
            Some(shared_types::preview::PreviewFailure::Cleanup),
            Some(shared_types::preview::PreviewStopReason::CleanupFailed),
            true,
        )
        .expect("failed cleanup");
    let data_path = data.path().to_path_buf();
    let worker = std::thread::spawn(move || {
        let store = store::open_peer_sql_store(&data_path).expect("owner store");
        let deadline = Instant::now() + STOP_REQUEST_DEADLINE;
        loop {
            let requested = store
                .get_durable_preview_session(identity.clone())
                .expect("read")
                .expect("record")
                .stop_requested;
            if requested {
                store
                    .advance_preview_session(
                        identity.clone(),
                        generation,
                        PreviewPhase::Stopping,
                        None,
                        Some(shared_types::preview::PreviewStopReason::Cancelled),
                        true,
                    )
                    .expect("stopping");
                store
                    .advance_preview_session(
                        identity,
                        generation,
                        PreviewPhase::Failed,
                        Some(shared_types::preview::PreviewFailure::Cleanup),
                        Some(shared_types::preview::PreviewStopReason::CleanupFailed),
                        true,
                    )
                    .expect("retry failed");
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(STOP_REQUEST_POLL);
        }
    });
    let (code, stopped) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert!(worker.join().expect("owner worker"));
    assert_ne!(code, 0, "{stopped}");
    assert_eq!(stopped["result"]["value"]["phase"], "failed");
    assert_eq!(stopped["result"]["value"]["cleanupError"], true);
    let failed = store
        .get_durable_preview_session_by_id(VM_SESSION_ID.to_owned())
        .expect("failed session")
        .expect("record");
    assert!(!gitvane_cli::commands::preview::foreground_session_complete(&failed.session));
    assert!(share.exists());
}

#[test]
fn preview_stop_rejects_stopped_session_with_recorded_vm_residue() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Stopping,
            None,
            Some(shared_types::preview::PreviewStopReason::Cancelled),
            false,
        )
        .expect("stopping");
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Stopped,
            None,
            Some(shared_types::preview::PreviewStopReason::Cancelled),
            false,
        )
        .expect("legacy stopped state");
    let pending = store.list_preview_recovery_vms().expect("VM records");
    assert_eq!(pending.len(), 1);
    let (code, outcome) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_ne!(code, 0, "{outcome}");
    assert_eq!(outcome["result"], json!({"kind":"unavailable","value":"workspace"}));
    assert!(share.exists());
    let session = store.get_preview_session(identity).expect("session").expect("record");
    assert_eq!(session.phase, PreviewPhase::Stopped);
}

#[test]
fn preview_logs_rejects_stopped_session_with_recorded_vm_residue() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Stopping,
            None,
            Some(shared_types::preview::PreviewStopReason::Cancelled),
            false,
        )
        .expect("stopping");
    store
        .advance_preview_session(
            identity,
            generation,
            PreviewPhase::Stopped,
            None,
            Some(shared_types::preview::PreviewStopReason::Cancelled),
            false,
        )
        .expect("legacy stopped state");
    let pending = store.list_preview_recovery_vms().expect("VM records");
    assert_eq!(pending.len(), 1);
    let (code, outcome) = run(data.path(), &fixture.path, &["logs", VM_SESSION_ID]);
    assert_ne!(code, 0, "{outcome}");
    assert_eq!(outcome["result"], json!({"kind":"unavailable","value":"workspace"}));
}

#[test]
fn preview_failed_session_status_and_logs_exit_nonzero() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Failed,
            Some(shared_types::preview::PreviewFailure::Guest),
            Some(shared_types::preview::PreviewStopReason::Completed),
            false,
        )
        .expect("failed session");
    let (status_code, status) = run(data.path(), &fixture.path, &["status", &encoded(&identity)]);
    assert_ne!(status_code, 0, "{status}");
    assert_eq!(status["result"], json!({"kind":"unavailable","value":"workspace"}));
    let (logs_code, logs) = run(data.path(), &fixture.path, &["logs", VM_SESSION_ID]);
    assert_ne!(logs_code, 0, "{logs}");
    assert_eq!(logs["result"], status["result"]);
}

#[test]
fn preview_status_reads_live_owner_state_from_durable_store() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("identity");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim owner")
    );
    let (code, status) = run(data.path(), &fixture.path, &["status", &encoded(&identity)]);
    assert_eq!(code, 0, "{status}");
    assert_eq!(status["result"]["value"]["phase"], "starting");
    assert!(status["result"]["value"]["guestRunning"].is_null());
}

#[test]
fn preview_logs_reads_persisted_tail_from_another_process() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("owner");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim owner")
    );
    store
        .put_preview_logs(identity, generation, b"recent output".to_vec(), 17)
        .expect("persist logs");
    let (code, logs) = run(data.path(), &fixture.path, &["logs", VM_SESSION_ID]);
    assert_eq!(code, 0, "{logs}");
    assert_eq!(logs["result"]["value"]["logs"], json!(b"recent output"));
    assert_eq!(logs["result"]["value"]["droppedLogBytes"], 17);
}

#[test]
fn preview_log_events_skip_seen_bytes_after_tail_eviction() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    store.put_preview_logs(identity.clone(), generation, b"latest".to_vec(), 10).expect("logs");
    let session = store.get_preview_session(identity).expect("session").expect("record");
    assert!(session.logs.len() > 0);
    let (new_bytes, next) =
        gitvane_cli::commands::preview::new_preview_log_bytes(&session, 12).expect("log delta");
    assert_eq!(new_bytes, b"test");
    assert_eq!(next, 16);
    let (new_bytes, next) = gitvane_cli::commands::preview::new_preview_log_bytes(&session, next)
        .expect("no duplicate logs");
    assert!(new_bytes.is_empty());
    assert_eq!(next, 16);
}

#[test]
fn preview_config_show_propose_and_authorize_use_ipc_outcomes() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let identity = identity(&fixture.path, &fixture.head.to_string());
    let identity_json = encoded(&identity);
    let (code, missing) = run(data.path(), &fixture.path, &["config", "show", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(missing["result"], json!({"kind":"unavailable","value":"configuration"}));

    let proposal = proposal();
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    let context = ResolutionContext::default();
    let (code, saved) = run(
        data.path(),
        &fixture.path,
        &["config", "propose", &identity_json, &encoded(&layers), &encoded(&context)],
    );
    assert_eq!(code, 0, "{saved}");
    assert_eq!(saved["command"], "preview.config.propose");
    assert!(saved["result"].is_null());

    let (code, shown) = run(data.path(), &fixture.path, &["config", "show", &identity_json]);
    assert_eq!(code, 0, "{shown}");
    assert_eq!(shown["result"]["kind"], "settings");
    assert_eq!(shown["result"]["value"]["proposal"], json!(proposal));

    let authorization = PreviewLocalAuthorization {
        proposal_sha256: proposal.digest().expect("digest"),
        secret_refs: Vec::new(),
        allowed_requirements: Vec::new(),
    };
    let (code, authorized) = run(
        data.path(),
        &fixture.path,
        &["config", "authorize", &identity_json, &encoded(&authorization)],
    );
    assert_eq!(code, 0, "{authorized}");
    assert_eq!(authorized["command"], "preview.config.authorize");
    assert!(authorized["result"].is_null());
    let (code, shown) = run(data.path(), &fixture.path, &["config", "show", &identity_json]);
    assert_eq!(code, 0, "{shown}");
    assert_eq!(shown["result"]["value"]["localAuthorization"], json!(authorization));
}

#[test]
fn preview_start_status_stop_and_logs_refuse_missing_sessions_with_typed_outcomes() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let identity_json = encoded(&identity(&fixture.path, &fixture.head.to_string()));
    let (code, start) = run(data.path(), &fixture.path, &["start", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(start["result"], json!({"kind":"unavailable","value":"repository"}));
    let (code, status) = run(data.path(), &fixture.path, &["status", &identity_json]);
    assert_ne!(code, 0);
    assert_eq!(status["result"], json!({"kind":"unavailable","value":"session"}));
    let (code, stop) = run(data.path(), &fixture.path, &["stop", VM_SESSION_ID]);
    assert_ne!(code, 0);
    assert_eq!(stop["result"], json!({"kind":"unavailable","value":"session"}));
    let (code, logs) = run(data.path(), &fixture.path, &["logs", VM_SESSION_ID]);
    assert_ne!(code, 0);
    assert_eq!(logs["result"], json!({"kind":"unavailable","value":"session"}));
}

#[test]
fn preview_identity_refuses_unlinked_repository_with_typed_outcome() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (code, reply) = run(
        data.path(),
        &fixture.path,
        &["identity", "missing-pull-request", &fixture.head.to_string()],
    );
    assert_ne!(code, 0, "{reply}");
    assert_eq!(reply["command"], "preview.identity");
    assert_eq!(reply["result"], json!({"kind":"unavailable","value":"repository"}));
}

fn linked_pull_request(
    data: &Path,
    repository: &Path,
    head: &str,
    base: Option<&str>,
) -> (store::RecordId, store::RecordId) {
    let sql = store::open_app_sql_store(data).expect("store");
    let local_id = store::RecordId::generate().expect("local id");
    let account_id = store::RecordId::generate().expect("account id");
    let provider_id = store::RecordId::generate().expect("provider id");
    let pull_id = store::RecordId::generate().expect("pull id");
    let common = git_engine::repository_identity(repository.to_str().expect("repository path"))
        .expect("common directory");
    let provider = store::ProviderRepositoryRecord {
        id: provider_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: "remote-id".to_owned(),
        display_name: "preview fixture".to_owned(),
        full_path: "fixture/preview".to_owned(),
    };
    tokio::runtime::Runtime::new().expect("runtime").block_on(async {
        sql.upsert_provider_account(store::ProviderAccountRecord {
            id: account_id,
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "fixture".to_owned(),
            credential_reference: store::CredentialReference::parse("keychain:fixture")
                .expect("reference"),
            login: Some("fixture".to_owned()),
        })
        .await
        .expect("account");
        sql.upsert_provider_repository(provider.clone()).await.expect("provider");
        sql.persist_repository_provider_link(
            store::RepositoryRecord {
                id: local_id,
                canonical_git_dir: store::LocalDirectoryPath::parse(
                    common.to_str().expect("common path"),
                )
                .expect("local path"),
                display_name: "preview fixture".to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            },
            provider,
            1,
        )
        .await
        .expect("link");
        sql.upsert_pull_request(store::PullRequestRecord {
            id: pull_id.clone(),
            provider_repository_id: provider_id.clone(),
            remote_pull_request_id: "preview-pr".to_owned(),
            number: 1,
            title: "preview fixture".to_owned(),
            state: store::PullRequestState::Open,
            head_oid: store::CommitOid::parse(head).expect("head"),
            fetched_at: 1,
            base_oid: base.map(store::CommitOid::parse).transpose().expect("base"),
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),
        })
        .await
        .expect("pull request");
    });
    (pull_id, provider_id)
}

fn linked_comparison_pair(
    data: &Path,
    fixture: &common::Fixture,
) -> (store::RecordId, PreviewIdentity, PreviewIdentity) {
    let base = fixture.head.to_string();
    let parent = fixture.repo.find_commit(fixture.head).expect("parent");
    let tree = parent.tree().expect("tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let head = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "head", &tree, &[&parent])
        .expect("head")
        .to_string();
    let (pull_id, provider_id) = linked_pull_request(data, &fixture.path, &head, Some(&base));
    let mut before = identity(&fixture.path, &base);
    before.provider_repository_id = provider_id.as_str().to_owned();
    before.pull_request_id = pull_id.as_str().to_owned();
    let mut after = identity(&fixture.path, &head);
    after.provider_repository_id = provider_id.as_str().to_owned();
    after.pull_request_id = pull_id.as_str().to_owned();
    (pull_id, before, after)
}

fn record_foreign_running_session(
    sql: &store::SqlStore,
    identity: &PreviewIdentity,
    data: &Path,
) -> std::path::PathBuf {
    let foreign = sql.begin_preview_session(identity.clone()).expect("foreign session");
    let owner = agents::current_process_identity_json().expect("foreign owner");
    assert!(
        sql.claim_preview_session_owner(identity.clone(), foreign.generation, None, owner)
            .expect("claim foreign owner")
    );
    sql.advance_preview_session(
        identity.clone(),
        foreign.generation,
        PreviewPhase::Starting,
        None,
        None,
        false,
    )
    .expect("starting");
    let share = data.join("foreign-share");
    std::fs::create_dir(&share).expect("foreign share");
    sql.record_preview_vm(
        identity.clone(),
        foreign.generation,
        OTHER_VM_SESSION_ID.to_owned(),
        share.to_str().expect("share path").to_owned(),
        data.join("foreign-scratch").to_str().expect("scratch path").to_owned(),
    )
    .expect("VM record");
    sql.advance_preview_session(
        identity.clone(),
        foreign.generation,
        PreviewPhase::Running,
        None,
        None,
        false,
    )
    .expect("running");
    share
}

#[test]
fn preview_identity_resolves_linked_pull_request() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let revision = fixture.head.to_string();
    let (pull_id, provider_id) = linked_pull_request(data.path(), &fixture.path, &revision, None);
    let (code, reply) = run(data.path(), &fixture.path, &["identity", pull_id.as_str(), &revision]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["command"], "preview.identity");
    assert_eq!(reply["result"]["kind"], "identity");
    assert_eq!(reply["result"]["value"]["providerRepositoryId"], provider_id.as_str());
    assert_eq!(reply["result"]["value"]["pullRequestId"], pull_id.as_str());
    assert_eq!(reply["result"]["value"]["revision"], revision);
}

#[test]
fn preview_compare_reports_unavailable_base_without_relabeling_head() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let head = fixture.head.to_string();
    let (pull_id, provider_id) = linked_pull_request(data.path(), &fixture.path, &head, None);
    let mut after = identity(&fixture.path, &head);
    after.provider_repository_id = provider_id.as_str().to_owned();
    after.pull_request_id = pull_id.as_str().to_owned();
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let configuration = proposal();
    sql.put_preview_layers(
        after,
        vec![PreviewProposalLayer {
            scope: ConfigurationScope::Repository,
            proposal: configuration.clone(),
        }],
        configuration.clone(),
    )
    .expect("configuration");
    let (code, reply) = run(data.path(), &fixture.path, &["compare", pull_id.as_str()]);
    assert_ne!(code, 0, "{reply}");
    assert_eq!(reply["command"], "preview.compare");
    assert_eq!(reply["result"]["kind"], "comparison");
    assert_eq!(
        reply["result"]["value"]["before"]["identity"],
        json!({"kind":"unavailable","value":"revision"})
    );
    assert_eq!(reply["result"]["value"]["after"]["identity"]["value"]["revision"], head);
    assert_eq!(
        reply["result"]["value"]["after"]["configurationSha256"],
        configuration.digest().expect("digest")
    );
    assert_eq!(reply["result"]["value"]["after"]["session"], Value::Null);
    assert!(reply["result"]["value"]["onDemand"].is_boolean());
}

#[test]
fn preview_compare_uses_on_demand_capacity_below_two_vm_budget() {
    assert_eq!(gitvane_cli::commands::preview::comparison_capacity_for_memory(None), 1);
    assert_eq!(
        gitvane_cli::commands::preview::comparison_capacity_for_memory(Some(
            EXPECTED_TWO_VM_MEMORY_BUDGET_BYTES - 1,
        )),
        1
    );
    assert_eq!(
        gitvane_cli::commands::preview::comparison_capacity_for_memory(Some(
            EXPECTED_TWO_VM_MEMORY_BUDGET_BYTES,
        )),
        2
    );
}

#[test]
fn preview_compare_launches_requested_side_first_within_capacity() {
    use gitvane_cli::commands::preview::{ComparisonSide, comparison_launch_sides};

    let on_demand = comparison_launch_sides(ComparisonSide::Before, 1);
    assert_eq!(on_demand.len(), 1);
    assert_eq!(on_demand, vec![ComparisonSide::Before]);
    let concurrent = comparison_launch_sides(ComparisonSide::After, 2);
    assert_eq!(concurrent.len(), 2);
    assert_eq!(concurrent, vec![ComparisonSide::After, ComparisonSide::Before]);
}

#[test]
fn preview_compare_preserves_foreign_session_when_capacity_is_full() {
    use gitvane_cli::commands::preview::{
        ComparisonSide, comparison_capacity_for_memory, run_foreground_compare_with_capacity,
    };

    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (pull_id, before, after) = linked_comparison_pair(data.path(), &fixture);
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let configuration = proposal();
    for identity in [&before, &after] {
        sql.put_preview_layers(
            identity.clone(),
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Repository,
                proposal: configuration.clone(),
            }],
            configuration.clone(),
        )
        .expect("configuration");
        sql.set_preview_authorization(
            identity.clone(),
            PreviewLocalAuthorization {
                proposal_sha256: configuration.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorization");
    }
    let share = record_foreign_running_session(&sql, &after, data.path());
    let global = gitvane_cli::GlobalArgs { repo: Some(fixture.path.clone()), ..Default::default() };
    let mut outputs = Vec::new();
    let code = tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(run_foreground_compare_with_capacity(
            &global,
            pull_id.as_str(),
            ComparisonSide::Before,
            comparison_capacity_for_memory(None),
            Some(data.path()),
            |output| {
                outputs.push(output);
                Ok(())
            },
        ))
        .expect("comparison");
    assert_ne!(code, 0);
    assert_eq!(outputs.len(), 1);
    assert_eq!(
        outputs[0].result["value"]["before"]["session"],
        json!({"kind":"unavailable","value":"capacity"})
    );
    assert_eq!(outputs[0].result["value"]["after"]["sessionId"], OTHER_VM_SESSION_ID);
    assert_eq!(outputs[0].text, "preview comparison unavailable\n");
    let record = sql.get_durable_preview_session(after).expect("foreign record").expect("session");
    assert!(!record.stop_requested);
    assert_eq!(record.session.phase, PreviewPhase::Running);
    assert!(share.exists());
}

#[test]
fn preview_compare_rejects_launch_when_another_pull_request_uses_the_only_vm_slot() {
    use gitvane_cli::commands::preview::{
        ComparisonSide, comparison_capacity_for_memory, run_foreground_compare_with_capacity,
    };

    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (pull_id, before, after) = linked_comparison_pair(data.path(), &fixture);
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let configuration = proposal();
    for identity in [&before, &after] {
        sql.put_preview_layers(
            identity.clone(),
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Repository,
                proposal: configuration.clone(),
            }],
            configuration.clone(),
        )
        .expect("configuration");
        sql.set_preview_authorization(
            identity.clone(),
            PreviewLocalAuthorization {
                proposal_sha256: configuration.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorization");
    }
    let mut foreign_identity = after.clone();
    foreign_identity.pull_request_id = "foreign-request".to_owned();
    let share = record_foreign_running_session(&sql, &foreign_identity, data.path());
    let global = gitvane_cli::GlobalArgs { repo: Some(fixture.path.clone()), ..Default::default() };
    let mut outputs = Vec::new();
    let code = tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(run_foreground_compare_with_capacity(
            &global,
            pull_id.as_str(),
            ComparisonSide::Before,
            comparison_capacity_for_memory(None),
            Some(data.path()),
            |output| {
                outputs.push(output);
                Ok(())
            },
        ))
        .expect("comparison");
    assert_ne!(code, 0);
    assert!(!outputs.is_empty());
    assert_eq!(outputs.len(), 1);
    assert_eq!(
        outputs[0].result["value"]["before"]["session"],
        json!({"kind":"unavailable","value":"capacity"})
    );
    assert_eq!(outputs[0].result["value"]["after"]["session"], Value::Null);
    let record = sql
        .get_durable_preview_session(foreign_identity)
        .expect("foreign record")
        .expect("session");
    assert!(!record.stop_requested);
    assert_eq!(record.session.phase, PreviewPhase::Running);
    assert!(share.exists());
}

#[test]
fn preview_compare_teardown_attempts_every_owned_session_and_combines_errors() {
    use gitvane_cli::commands::preview::{OwnedComparisonSession, stop_owned_comparison_sessions};

    let fixture = common::repository();
    let owned = [
        OwnedComparisonSession {
            identity: identity(&fixture.path, &fixture.head.to_string()),
            session_id: VM_SESSION_ID.to_owned(),
        },
        OwnedComparisonSession {
            identity: identity(&fixture.path, &fixture.head.to_string()),
            session_id: OTHER_VM_SESSION_ID.to_owned(),
        },
    ];
    assert!(!owned.is_empty());
    let mut attempted = Vec::new();
    let error = stop_owned_comparison_sessions(&owned, |session_id| {
        attempted.push(session_id.to_owned());
        Err::<PreviewSessionOutcome, Error>(Error::Ipc { detail: session_id.to_owned() })
    })
    .expect_err("combined teardown error");
    assert_eq!(attempted.len(), owned.len());
    assert_eq!(
        attempted,
        owned.iter().map(|session| session.session_id.clone()).collect::<Vec<_>>()
    );
    let Error::Ipc { detail } = error else { panic!("unexpected teardown error") };
    assert!(detail.contains(VM_SESSION_ID));
    assert!(detail.contains(OTHER_VM_SESSION_ID));
}

fn assert_comparison_guard_stops_after_failure(
    sessions: usize,
    failure: impl FnOnce() -> Result<(), Error>,
) {
    use gitvane_cli::commands::preview::ComparisonSessionGuard;
    use std::cell::RefCell;
    use std::rc::Rc;

    let fixture = common::repository();
    let attempted = Rc::new(RefCell::new(Vec::new()));
    let stop_attempted = Rc::clone(&attempted);
    let result = (|| {
        let mut guard = ComparisonSessionGuard::new(move |identity, generation| {
            stop_attempted.borrow_mut().push((identity, generation));
            Err(Error::Ipc { detail: "stop failed".to_owned() })
        });
        for generation in COMPARISON_GUARD_GENERATION..COMPARISON_GUARD_GENERATION + sessions as u64
        {
            guard.track(identity(&fixture.path, &fixture.head.to_string()), generation);
        }
        failure()?;
        Ok(())
    })();
    assert!(result.is_err());
    let attempted = attempted.borrow();
    assert!(!attempted.is_empty());
    assert_eq!(attempted.len(), sessions);
}

#[test]
fn preview_compare_guard_stops_both_sessions_when_output_fails() {
    assert_comparison_guard_stops_after_failure(2, || {
        Err(Error::Ipc { detail: "output failed".to_owned() })
    });
}

#[test]
fn preview_compare_guard_stops_session_when_signal_setup_fails() {
    assert_comparison_guard_stops_after_failure(1, || {
        Err(Error::Ipc { detail: "signal setup failed".to_owned() })
    });
}

#[test]
fn preview_compare_guard_stops_first_session_when_second_launch_fails() {
    assert_comparison_guard_stops_after_failure(1, || {
        Err(Error::Ipc { detail: "second launch failed".to_owned() })
    });
}

#[test]
fn preview_compare_requires_authorization_before_reporting_prepared() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (pull_id, before, after) = linked_comparison_pair(data.path(), &fixture);
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let configuration = proposal();
    for identity in [before, after] {
        sql.put_preview_layers(
            identity,
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Repository,
                proposal: configuration.clone(),
            }],
            configuration.clone(),
        )
        .expect("configuration");
    }
    let (code, reply) = run(data.path(), &fixture.path, &["compare", pull_id.as_str()]);
    assert_ne!(code, 0, "{reply}");
    assert_eq!(reply["class"], "unavailable");
    assert_eq!(
        reply["result"]["value"]["before"]["session"],
        json!({"kind":"unavailable","value":"authorization"})
    );
    assert_eq!(
        reply["result"]["value"]["after"]["session"],
        json!({"kind":"unavailable","value":"authorization"})
    );
    let plain = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data.path())
        .arg("--repo")
        .arg(&fixture.path)
        .arg("preview")
        .args(["compare", pull_id.as_str()])
        .output()
        .expect("plain compare");
    assert!(!plain.status.success());
    assert_eq!(
        String::from_utf8(plain.stdout).expect("stdout"),
        "preview comparison unavailable\n"
    );
}

#[test]
fn preview_compare_before_side_keeps_missing_base_unavailable() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let head = fixture.head.to_string();
    let (pull_id, provider_id) = linked_pull_request(data.path(), &fixture.path, &head, None);
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let mut after = identity(&fixture.path, &head);
    after.provider_repository_id = provider_id.as_str().to_owned();
    after.pull_request_id = pull_id.as_str().to_owned();
    let session = sql.begin_preview_session(after.clone()).expect("session");
    let owner = agents::current_process_identity_json().expect("owner");
    assert!(
        sql.claim_preview_session_owner(after.clone(), session.generation, None, owner)
            .expect("claim owner")
    );
    sql.advance_preview_session(
        after.clone(),
        session.generation,
        PreviewPhase::Starting,
        None,
        None,
        false,
    )
    .expect("starting");
    sql.advance_preview_session(
        after,
        session.generation,
        PreviewPhase::Running,
        None,
        None,
        false,
    )
    .expect("running");
    let (code, reply) =
        run(data.path(), &fixture.path, &["compare", pull_id.as_str(), "--side", "before"]);
    assert_ne!(code, 0, "{reply}");
    assert_eq!(
        reply["result"]["value"]["before"]["identity"],
        json!({"kind":"unavailable","value":"revision"})
    );
    assert_eq!(reply["result"]["value"]["after"]["identity"]["value"]["revision"], head);
    assert_eq!(reply["result"]["value"]["before"]["session"], Value::Null);
    assert_eq!(reply["result"]["value"]["after"]["session"]["value"]["phase"], "running");
}

#[test]
fn preview_compare_marks_force_pushed_pair_stale_without_relabeling_it() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let head = fixture.head.to_string();
    let (pull_id, _) = linked_pull_request(data.path(), &fixture.path, &head, None);
    let (code, reply) = run(data.path(), &fixture.path, &["compare", pull_id.as_str()]);
    assert_ne!(code, 0, "{reply}");
    let outcome: PreviewComparisonOutcome =
        serde_json::from_value(reply["result"].clone()).expect("comparison");
    let PreviewComparisonOutcome::Comparison(comparison) = outcome else {
        panic!("comparison unavailable")
    };
    let PreviewIdentityOutcome::Identity(mut next_head) = comparison.after.identity.clone() else {
        panic!("head unavailable")
    };
    next_head.revision = "f".repeat(PREVIEW_OID_BYTES);
    assert_ne!(next_head.revision, head);
    let current =
        PreviewComparisonIdentityOutcome::Comparison(Box::new(PreviewComparisonIdentities {
            before: comparison.before.identity.clone(),
            after: PreviewIdentityOutcome::Identity(next_head),
        }));
    assert!(gitvane_cli::commands::preview::comparison_is_stale(&current, &comparison));
    let PreviewIdentityOutcome::Identity(original_head) = &comparison.after.identity else {
        panic!("original head unavailable")
    };
    assert_eq!(original_head.revision, head);
}

#[test]
fn preview_compare_preserves_unequal_side_readiness() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let base = fixture.head.to_string();
    let parent = fixture.repo.find_commit(fixture.head).expect("parent");
    let tree = parent.tree().expect("tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let head = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "head", &tree, &[&parent])
        .expect("head")
        .to_string();
    let (pull_id, provider_id) =
        linked_pull_request(data.path(), &fixture.path, &head, Some(&base));
    let sql = store::open_app_sql_store(data.path()).expect("store");
    let mut before = identity(&fixture.path, &base);
    before.provider_repository_id = provider_id.as_str().to_owned();
    before.pull_request_id = pull_id.as_str().to_owned();
    let mut after = identity(&fixture.path, &head);
    after.provider_repository_id = provider_id.as_str().to_owned();
    after.pull_request_id = pull_id.as_str().to_owned();
    let owner = agents::current_process_identity_json().expect("owner");
    for (side, phase) in [(before, PreviewPhase::Running), (after, PreviewPhase::Ready)] {
        let session = sql.begin_preview_session(side.clone()).expect("session");
        assert!(
            sql.claim_preview_session_owner(side.clone(), session.generation, None, owner.clone())
                .expect("claim owner")
        );
        sql.advance_preview_session(
            side.clone(),
            session.generation,
            PreviewPhase::Starting,
            None,
            None,
            false,
        )
        .expect("starting");
        sql.advance_preview_session(side, session.generation, phase, None, None, false)
            .expect("readiness");
    }
    let (code, reply) = run(data.path(), &fixture.path, &["compare", pull_id.as_str()]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["result"]["value"]["before"]["session"]["value"]["phase"], "running");
    assert_eq!(reply["result"]["value"]["after"]["session"]["value"]["phase"], "ready");
    assert_eq!(reply["result"]["value"]["before"]["identity"]["value"]["revision"], base);
    assert_eq!(reply["result"]["value"]["after"]["identity"]["value"]["revision"], head);
}

#[test]
fn preview_stop_pair_tears_down_both_durable_sessions() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let parent = fixture.repo.find_commit(fixture.head).expect("parent");
    let tree = parent.tree().expect("tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let other_revision = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "other", &tree, &[&parent])
        .expect("other revision")
        .to_string();
    let (_, _, before_share, _) =
        recorded_vm_with_id(data.path(), &fixture.path, &fixture.head.to_string(), VM_SESSION_ID);
    let (_, _, after_share, _) =
        recorded_vm_with_id(data.path(), &fixture.path, &other_revision, OTHER_VM_SESSION_ID);
    let (code, reply) =
        run(data.path(), &fixture.path, &["stop", VM_SESSION_ID, "--other", OTHER_VM_SESSION_ID]);
    assert_eq!(code, 0, "{reply}");
    let sessions = reply["result"]["sessions"].as_array().expect("sessions");
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["outcome"]["value"]["phase"], "stopped");
    assert_eq!(sessions[1]["outcome"]["value"]["phase"], "stopped");
    assert!(!before_share.exists());
    assert!(!after_share.exists());
}

#[test]
fn preview_route_reports_unavailable_for_each_missing_side() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (code, reply) = run(
        data.path(),
        &fixture.path,
        &["route", VM_SESSION_ID, "/health", "--other", OTHER_VM_SESSION_ID],
    );
    assert_ne!(code, 0, "{reply}");
    let sessions = reply["result"]["sessions"].as_array().expect("sessions");
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["availability"], "unavailable");
    assert_eq!(sessions[1]["availability"], "unavailable");
}

#[test]
fn preview_endpoint_returns_live_owner_url() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, _share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let owner = agents::current_process_identity_json().expect("owner");
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), generation, None, owner)
            .expect("claim owner")
    );
    store
        .advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Running,
            None,
            None,
            false,
        )
        .expect("running");
    store.set_preview_endpoint(identity, generation, ENDPOINT.to_owned()).expect("endpoint");
    let (code, reply) = run(data.path(), &fixture.path, &["endpoint", VM_SESSION_ID]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["command"], "preview.endpoint");
    assert_eq!(reply["result"]["kind"], "session");
    assert_eq!(reply["result"]["value"]["endpoint"], ENDPOINT);
}

#[test]
fn preview_endpoint_refuses_missing_session_with_typed_outcome() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (code, reply) = run(data.path(), &fixture.path, &["endpoint", VM_SESSION_ID]);
    assert_ne!(code, 0, "{reply}");
    assert_eq!(reply["command"], "preview.endpoint");
    assert_eq!(reply["result"], json!({"kind":"unavailable","value":"session"}));
}

#[test]
fn missing_repository_refuses_every_preview_verb_without_creating_store() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let missing = data.path().join("missing");
    let identity_json = encoded(&identity(&fixture.path, &fixture.head.to_string()));
    let layers = encoded(&vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal(),
    }]);
    let context = encoded(&ResolutionContext::default());
    let authorization = encoded(&PreviewLocalAuthorization {
        proposal_sha256: proposal().digest().expect("digest"),
        secret_refs: Vec::new(),
        allowed_requirements: Vec::new(),
    });
    let revision = fixture.head.to_string();
    let commands: [&[&str]; 9] = [
        &["identity", "missing-pull-request", &revision],
        &["config", "show", &identity_json],
        &["config", "propose", &identity_json, &layers, &context],
        &["config", "authorize", &identity_json, &authorization],
        &["start", &identity_json],
        &["status", &identity_json],
        &["stop", VM_SESSION_ID],
        &["logs", VM_SESSION_ID],
        &["endpoint", VM_SESSION_ID],
    ];
    assert!(commands.len() > 0);
    for command in commands {
        let (code, reply) = run(data.path(), &missing, command);
        assert_ne!(code, 0, "{reply}");
        assert_eq!(reply["result"], json!({"kind":"unavailable","value":"repository"}));
    }
}

#[test]
fn mcp_advertises_preview_verbs_and_returns_typed_unavailable_status() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data.path())
        .arg("--repo")
        .arg(&fixture.path)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("mcp");
    let mut input = child.stdin.take().expect("mcp input");
    let mut output = BufReader::new(child.stdout.take().expect("mcp output"));
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .expect("list request");
    input.flush().expect("flush list");
    let mut line = String::new();
    output.read_line(&mut line).expect("list response");
    let listed: Value = serde_json::from_str(&line).expect("list JSON");
    let tools = listed["result"]["tools"].as_array().expect("tools");
    assert!(!tools.is_empty());
    let names = tools.iter().filter_map(|tool| tool["name"].as_str()).collect::<Vec<_>>();
    assert!(names.len() > 0);
    for name in [
        "preview.config.show",
        "preview.config.propose",
        "preview.identity",
        "preview.start",
        "preview.route",
        "preview.status",
        "preview.stop",
        "preview.logs",
        "preview.endpoint",
    ] {
        assert!(names.contains(&name), "missing {name}");
    }
    assert!(!names.contains(&"preview.config.authorize"));
    assert!(!names.contains(&"preview.compare"));
    line.clear();
    writeln!(
        input,
        "{}",
        json!({
            "jsonrpc":"2.0",
            "id":2,
            "method":"tools/call",
            "params":{
                "name":"preview.status",
                "arguments":{"identity":encoded(&identity(&fixture.path, &fixture.head.to_string()))}
            }
        })
    )
    .expect("status request");
    input.flush().expect("flush status");
    output.read_line(&mut line).expect("status response");
    let status: Value = serde_json::from_str(&line).expect("status JSON");
    assert_eq!(status["result"]["isError"], true);
    assert_eq!(
        status["result"]["structuredContent"]["result"],
        json!({"kind":"unavailable","value":"session"})
    );
    drop(input);
    child.wait().expect("mcp exit");
}
