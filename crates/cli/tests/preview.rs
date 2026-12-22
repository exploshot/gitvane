use crate::common;

use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity,
    PreviewLocalAuthorization, PreviewPhase, PreviewProposal, PreviewProposalLayer,
    PreviewReadiness,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use workspace_runtime::preview_guest_layers::{GuestLayerProvision, PreviewGuestLayers};

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PORT: u16 = 3000;
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_VM_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";
const ENDPOINT: &str = "http://127.0.0.1:43174";
const STOP_REQUEST_DEADLINE: Duration = Duration::from_secs(3);
const STOP_REQUEST_POLL: Duration = Duration::from_millis(20);
const SINGLE_VM_CAPACITY: usize = 1;
const DUAL_VM_CAPACITY: usize = 2;
const PREVIEW_ROUTE_OK: u16 = 200;
const CONFIRMED_STOP_AT_MS: u64 = 1;
const FIXTURE_PROVIDER_ID: &str = "00000000000000000000000000000001";
const FIXTURE_PULL_REQUEST_ID: &str = "00000000000000000000000000000002";
fn identity(repository: &Path, revision: &str) -> PreviewIdentity {
    let common = git_engine::repository_identity(repository.to_str().expect("repository path"))
        .expect("git directory");
    PreviewIdentity {
        repository_identity: RepositoryIdentity::from_directory(&common)
            .expect("repository identity")
            .as_str()
            .to_owned(),
        provider_repository_id: FIXTURE_PROVIDER_ID.to_owned(),
        pull_request_id: FIXTURE_PULL_REQUEST_ID.to_owned(),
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
            None,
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
        .set_preview_session_repository_path(
            identity.clone(),
            session.generation,
            repository.to_str().expect("repository path").to_owned(),
        )
        .expect("record repository path");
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
    std::fs::create_dir_all(&scratch_root).expect("scratch root");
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
    store
        .confirm_preview_vm_stopped(identity.clone(), generation, CONFIRMED_STOP_AT_MS)
        .expect("guest stop proof");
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
fn preview_stop_refuses_a_session_from_another_repository_before_guest_cleanup() {
    let fixture = common::repository();
    let other = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (store, identity, share, generation) =
        recorded_vm(data.path(), &fixture.path, &fixture.head.to_string());
    let (code, refusal) = run(data.path(), &other.path, &["stop", VM_SESSION_ID]);
    assert_ne!(code, 0);
    common::assert_failure(&refusal, "repository_not_in_session", "refused");
    assert!(share.exists());
    let session = store.get_preview_session(identity).expect("session").expect("record");
    assert_eq!(session.generation, generation);
    assert_eq!(session.phase, PreviewPhase::Starting);
}

#[test]
fn preview_stop_pair_checks_both_repository_grants_before_teardown() {
    let first = common::repository();
    let second = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (first_store, _, first_share, _) =
        recorded_vm_with_id(data.path(), &first.path, &first.head.to_string(), VM_SESSION_ID);
    common::close_gui_owner(&first_store, data.path());
    drop(first_store);
    let (_store, _, second_share, _) = recorded_vm_with_id(
        data.path(),
        &second.path,
        &second.head.to_string(),
        OTHER_VM_SESSION_ID,
    );
    assert!(first_share.exists());
    assert!(second_share.exists());
    let (code, refusal) =
        run(data.path(), &first.path, &["stop", VM_SESSION_ID, "--other", OTHER_VM_SESSION_ID]);
    assert_ne!(code, 0);
    common::assert_failure(&refusal, "repository_not_in_session", "refused");
    assert!(first_share.exists());
    assert!(second_share.exists());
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
    assert_eq!(stopped["status"], "failure");
    assert!(stopped["message"].as_str().expect("cause").contains("liveness cannot be proven"));
    assert!(share.exists());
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

fn linked_pull_request(
    data: &Path,
    repository: &Path,
    head: &str,
    base: Option<&str>,
) -> (store::RecordId, store::RecordId) {
    let (pull_id, provider_id, ()) =
        linked_pull_request_with_after_seed(data, repository, head, base, || ());
    (pull_id, provider_id)
}

fn linked_pull_request_with_after_seed<T>(
    data: &Path,
    repository: &Path,
    head: &str,
    base: Option<&str>,
    after_seed: impl FnOnce() -> T,
) -> (store::RecordId, store::RecordId, T) {
    let sql = store::open_peer_sql_store(data).expect("store");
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
            display: Default::default(),
        })
        .await
        .expect("pull request");
    });
    let after_seed_result = after_seed();
    (pull_id, provider_id, after_seed_result)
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

fn authorize_comparison_pair(sql: &store::SqlStore, identities: &[PreviewIdentity]) {
    assert!(identities.len() >= DUAL_VM_CAPACITY);
    for identity in identities {
        authorize_preview_identity(sql, identity);
    }
}

fn authorize_preview_identity(sql: &store::SqlStore, identity: &PreviewIdentity) {
    let configuration = proposal();
    sql.put_preview_layers(
        identity.clone(),
        vec![PreviewProposalLayer {
            scope: ConfigurationScope::Repository,
            proposal: configuration.clone(),
        }],
        configuration.clone(),
        None,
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
            None,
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
            gitvane_cli::commands::preview::ForegroundCompareOptions {
                capacity: comparison_capacity_for_memory(None),
                data_directory: Some(data.path()),
                guest: None,
            },
            gitvane_cli::commands::preview::preview_signals,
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

struct CompareGuest {
    stops: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl workspace_runtime::preview::PreviewGuest for CompareGuest {
    fn stop(&self) -> workspace_runtime::preview::PreviewGuestStop {
        self.stops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        workspace_runtime::preview::PreviewGuestStop::Stopped
    }

    fn wait(&self) -> shared_errors::Result<Option<()>> {
        Ok(None)
    }

    fn logs(&self) -> shared_errors::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }

    fn endpoint(&self) -> Option<String> {
        Some(ENDPOINT.to_owned())
    }

    fn bootstrap_url(&self) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn probe_route(&self, _route: &str) -> shared_errors::Result<u16> {
        Ok(PREVIEW_ROUTE_OK)
    }
}

struct InstalledGuestLayers;

impl PreviewGuestLayers for InstalledGuestLayers {
    fn ensure<'a>(&'a self, _layers: &'a [&'static str]) -> GuestLayerProvision<'a> {
        Box::pin(async { Ok(()) })
    }
}

struct CompareLauncher {
    launches: std::sync::atomic::AtomicUsize,
    stops: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    refuse_second: bool,
}

impl CompareLauncher {
    fn new(refuse_second: bool) -> Self {
        Self {
            launches: std::sync::atomic::AtomicUsize::new(0),
            stops: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            refuse_second,
        }
    }
}

impl workspace_runtime::preview::PreviewGuestLauncher for CompareLauncher {
    fn launch(
        &self,
        request: workspace_runtime::preview::PreviewLaunchRequest<'_>,
        record: &dyn Fn(agents::microvm::preview::PreviewVmOwnership) -> shared_errors::Result<()>,
    ) -> shared_errors::Result<std::sync::Arc<dyn workspace_runtime::preview::PreviewGuest>> {
        use std::sync::atomic::Ordering;

        let launch_number = self.launches.fetch_add(1, Ordering::SeqCst);
        if self.refuse_second && launch_number == SINGLE_VM_CAPACITY {
            return Err(Error::Validation { reason: "launch refused".to_owned() });
        }
        let session_id = if launch_number == 0 { VM_SESSION_ID } else { OTHER_VM_SESSION_ID };
        let root = request.snapshot_path.parent().expect("snapshot root");
        record(agents::microvm::preview::PreviewVmOwnership {
            session_id: shared_errors::MicroVmSessionId::try_from(session_id.to_owned())
                .expect("session id"),
            share_path: root.join(format!("gitvane-preview-{session_id}")),
            scratch_path: root.join(session_id).join("scratch.raw"),
            liveness: shared_types::preview::GuestLiveness::Unknown,
            launched: false,
        })?;
        Ok(std::sync::Arc::new(CompareGuest { stops: std::sync::Arc::clone(&self.stops) }))
    }

    fn recover(
        &self,
        _ownership: &agents::microvm::preview::PreviewVmOwnership,
    ) -> shared_errors::Result<()> {
        Ok(())
    }
}

#[test]
fn preview_compare_output_failure_stops_the_launched_session() {
    use gitvane_cli::commands::preview::{
        ComparisonSide, preview_signals, run_foreground_compare_with_capacity,
    };
    use std::sync::atomic::Ordering;

    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let (pull_id, before, after) = linked_comparison_pair(data.path(), &fixture);
    let sql = store::open_app_sql_store(data.path()).expect("store");
    authorize_comparison_pair(&sql, &[before.clone(), after]);
    let launcher = std::sync::Arc::new(CompareLauncher::new(false));
    let global = gitvane_cli::GlobalArgs { repo: Some(fixture.path.clone()), ..Default::default() };
    let result = tokio::runtime::Runtime::new().expect("runtime").block_on(
        run_foreground_compare_with_capacity(
            &global,
            pull_id.as_str(),
            ComparisonSide::Before,
            gitvane_cli::commands::preview::ForegroundCompareOptions {
                capacity: SINGLE_VM_CAPACITY,
                data_directory: Some(data.path()),
                guest: Some(gitvane_cli::commands::preview::InjectedPreviewGuest {
                    launcher: launcher.clone(),
                    layers: std::sync::Arc::new(InstalledGuestLayers),
                }),
            },
            preview_signals,
            |_| Err(Error::Ipc { detail: "output failed".to_owned() }.into()),
        ),
    );
    assert!(result.is_err());
    assert_eq!(launcher.launches.load(Ordering::SeqCst), SINGLE_VM_CAPACITY);
    assert_eq!(launcher.stops.load(Ordering::SeqCst), SINGLE_VM_CAPACITY);
    let session = sql.get_preview_session(before).expect("session").expect("owned session");
    assert_eq!(session.phase, PreviewPhase::Stopped);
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
            None,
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
fn preview_configuration_reports_a_corrupt_store_cause_once() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let identity = identity(&fixture.path, &fixture.head.to_string());
    std::fs::write(store::durable_engine_path(data.path()), b"corrupt preview store")
        .expect("corrupt store file");
    let expected = store::open_peer_sql_store(data.path()).err().expect("store error").to_string();
    let (code, reply) = run(data.path(), &fixture.path, &["config", "show", &encoded(&identity)]);
    assert_ne!(code, 0);
    assert_eq!(reply["status"], "failure");
    assert_eq!(
        reply["message"].as_str().expect("error text").matches(expected.as_str()).count(),
        1
    );
    assert!(reply["result"].is_null());
}
