use git2::{Repository, Signature};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::preview::{
    GuestLiveness, PREVIEW_OID_BYTES, PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand,
    PreviewConfigurationOutcome, PreviewIdentity, PreviewPhase, PreviewProposal,
    PreviewProposalLayer, PreviewReadiness, PreviewSession, PreviewSessionOutcome,
    PreviewStartAuthorization, PreviewStartOutcome, PreviewStopReason, PreviewUnavailable,
    StartPreviewRequest,
};
use shared_types::repository_configuration::ConfigurationScope;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use store::open_app_sql_store;
use workspace_runtime::preview::{
    PreviewClock, PreviewGuest, PreviewGuestLauncher, PreviewGuestLimits, PreviewGuestStop,
    PreviewLaunchRequest, PreviewService, prepare_preview_workspace,
};
use workspace_runtime::preview_adapter::PreviewAdapterState;
use workspace_runtime::preview_guest_layers::{GuestLayerProvision, PreviewGuestLayers};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const ADAPTER_SESSION_ID: &str = "preview-session";
const ADAPTER_REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn adapter_initial_sources_report_the_missing_file_instead_of_an_empty_manifest() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let result = state.source_paths(&["src/Missing.vue".to_owned()]);
    assert!(matches!(result, Err(Error::PreviewSourceUnavailable {
        path,
        reason: PreviewSourceUnavailableReason::NotFound,
    }) if path == root.path().join("src/Missing.vue")));
}

#[test]
fn adapter_root_lookup_preserves_a_symlink_loop_cause() {
    let root = adapter_root();
    let looping = root.path().join("loop");
    symlink("loop", &looping).unwrap();
    let mut state = PreviewAdapterState::new(looping.clone());
    assert!(matches!(
        state.source_paths(&["src/App.vue".to_owned()]),
        Err(Error::PreviewSourceUnavailable { path, reason: PreviewSourceUnavailableReason::Other })
            if path == looping
    ));
}

fn adapter_wire(message: serde_json::Value) -> String {
    adapter_wire_epoch(message, 0)
}

fn adapter_wire_epoch(message: serde_json::Value, document_epoch: u64) -> String {
    serde_json::json!({
        "sessionId": ADAPTER_SESSION_ID,
        "revision": ADAPTER_REVISION,
        "documentEpoch": document_epoch,
        "message": message,
    })
    .to_string()
}

fn adapter_handshake(capabilities: &[&str]) -> String {
    adapter_wire(serde_json::json!({
        "kind": "handshake",
        "value": {
            "protocolVersion": 1,
            "adapterName": "test-adapter",
            "adapterVersion": "1.0",
            "buildMode": "developmentClient",
            "capabilities": capabilities,
        }
    }))
}

fn adapter_instance(instance_id: &str, path: &str) -> serde_json::Value {
    serde_json::json!({
        "instanceId": instance_id,
        "source": {"path": path, "line": 3, "column": 2, "evidence": "compilerSourceMap"},
        "rootId": null,
    })
}

fn adapter_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("adapter root");
    std::fs::create_dir(root.path().join("src")).expect("source directory");
    std::fs::write(root.path().join("src/App.vue"), "component").expect("source file");
    root
}

#[test]
fn preview_adapter_tracks_multiple_mounts_unmounts_and_reuse() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("handshake");
    for instance_id in ["first", "second"] {
        let mounted = adapter_wire(
            serde_json::json!({"kind":"mounted", "value":adapter_instance(instance_id, "src/App.vue")}),
        );
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("mount");
    }
    state.can_focus("first").expect("first instance");
    state.can_focus("second").expect("second instance");
    let unmounted =
        adapter_wire(serde_json::json!({"kind":"unmounted", "value":{"instanceId":"first"}}));
    state.accept_raw(&unmounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("unmount");
    assert!(state.can_focus("first").is_err());
    state.can_focus("second").expect("the other instance stays mounted");
    let reused = adapter_wire(
        serde_json::json!({"kind":"reused", "value":adapter_instance("second", "src/App.vue")}),
    );
    state.accept_raw(&reused, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("reuse");
    state.can_focus("second").expect("reused instance");
    state.reset();
    assert!(state.can_focus("second").is_err());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("new handshake");
    assert!(state.accept_raw(&reused, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());

    assert!(PreviewAdapterState::unavailable().can_focus("first").is_err());

    let paths = vec!["src/App.vue".to_owned()];
    state.source_paths(&paths).expect("manifest before root loss");
    assert_eq!(state.document_source_paths(), paths);
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("handshake before root loss");
    state
        .accept_raw(
            &adapter_wire(serde_json::json!({"kind":"mounted", "value":adapter_instance("first", "src/App.vue")})),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("mount before root loss");
    state.can_focus("first").expect("mounted before root loss");
    let moved = tempfile::tempdir().expect("moved snapshot parent");
    std::fs::rename(root.path(), moved.path().join("original")).expect("move snapshot root away");
    assert!(matches!(
        state.can_focus("first"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert!(state.document_source_paths().is_empty());
    assert!(matches!(
        state.accept_raw(&reused, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    std::fs::rename(moved.path().join("original"), root.path())
        .expect("restore original snapshot root");
    assert!(matches!(
        state.accept_raw(
            &adapter_handshake(&["sourceMapping"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION
        ),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    std::fs::rename(root.path(), moved.path().join("original"))
        .expect("move original snapshot root away again");
    std::fs::create_dir(root.path()).expect("replacement snapshot root");
    assert!(matches!(
        state.accept_raw(
            &adapter_handshake(&["sourceMapping"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        ),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
}

#[test]
fn preview_adapter_rejects_malformed_and_oversized_messages() {
    let root = adapter_root();
    for wrong in [
        "{".to_owned(),
        "x".repeat(shared_types::preview::MAX_PREVIEW_ADAPTER_MESSAGE_BYTES + 1),
        adapter_wire(serde_json::json!({"kind":"futureMessage"})),
        adapter_wire(serde_json::json!({"kind":"error","unexpected":true})),
    ] {
        let mut state = PreviewAdapterState::new(root.path().to_path_buf());
        assert!(state.accept_raw(&wrong, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
    }
}

#[test]
fn preview_adapter_rejects_traversal_and_unnegotiated_roots() {
    let root = adapter_root();
    let unsafe_paths = ["../src/App.vue", "/tmp/App.vue", "src/../App.vue"];
    for path in unsafe_paths {
        let mut state = PreviewAdapterState::new(root.path().to_path_buf());
        state
            .accept_raw(
                &adapter_handshake(&["sourceMapping"]),
                ADAPTER_SESSION_ID,
                ADAPTER_REVISION,
            )
            .expect("handshake");
        let mounted = adapter_wire(
            serde_json::json!({"kind":"mounted", "value":adapter_instance("first", path)}),
        );
        assert!(matches!(
            state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
            Err(shared_errors::Error::Validation { .. })
        ));
    }
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    let mut instance = adapter_instance("portal", "src/App.vue");
    instance["rootId"] = serde_json::json!("portal-root");
    let mounted = adapter_wire(serde_json::json!({"kind":"mounted", "value":instance}));
    assert!(state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
}

#[test]
fn preview_adapter_rejects_sources_resolving_outside_revision_root() {
    let root = adapter_root();
    let outside = tempfile::tempdir().expect("outside directory");
    std::fs::write(outside.path().join("Outside.vue"), "outside").expect("outside source");
    std::os::unix::fs::symlink(
        outside.path().join("Outside.vue"),
        root.path().join("src/Alias.vue"),
    )
    .expect("source symlink");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    let mounted = adapter_wire(
        serde_json::json!({"kind":"mounted", "value":adapter_instance("first", "src/Alias.vue")}),
    );
    assert!(state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
}

#[test]
fn preview_adapter_drops_previous_document_messages_after_navigation() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("handshake");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("first", "src/App.vue")
    }));
    state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("mount");
    assert!(state.can_focus("first").is_ok());
    let replacement = root.path().join("src/Replacement.vue");
    std::fs::write(&replacement, "replacement component").expect("replacement contents");
    std::fs::rename(replacement, root.path().join("src/App.vue")).expect("replace source");
    assert!(matches!(
        state.can_focus("first"),
        Err(shared_errors::Error::RepositoryPathUnavailable { .. })
    ));
}

#[test]
fn preview_adapter_removed_source_becomes_unavailable_on_focus() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let paths = vec!["src/App.vue".to_owned()];
    assert!(!paths.is_empty());
    state.source_paths(&paths).expect("source manifest");
    assert_eq!(state.document_source_paths(), paths);
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("handshake");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("first", "src/App.vue")
    }));
    state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("mount");
    std::fs::remove_file(root.path().join("src/App.vue")).expect("remove source");
    assert!(matches!(
        state.can_focus("first"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert!(state.document_source_paths().is_empty());
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
}

#[test]
fn preview_adapter_revision_source_removed_before_first_mount_is_unavailable() {
    let root = adapter_root();
    let source = root.path().join("src/App.vue");
    let mut state = PreviewAdapterState::for_revision(
        root.path().to_path_buf(),
        vec!["src/App.vue".to_owned()],
    );
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    std::fs::remove_file(&source).expect("remove revision source");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("first", "src/App.vue")
    }));
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            path,
            reason: PreviewSourceUnavailableReason::NotFound,
        }) if path == source
    ));
}

#[test]
fn preview_adapter_source_parent_that_is_a_file_reports_unavailable() {
    let root = adapter_root();
    let path = root.path().join("src/App.vue/Child.vue");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("child", "src/App.vue/Child.vue")
    }));
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            path: unavailable,
            reason: PreviewSourceUnavailableReason::Other
        }) if unavailable == path
    ));
}

#[test]
fn preview_adapter_directory_source_before_first_mount_reports_unavailable() {
    let root = adapter_root();
    let source = root.path().join("src/App.vue");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    std::fs::remove_file(&source).expect("remove source file");
    std::fs::create_dir(&source).expect("replace source with directory");
    let resolved_source = source.canonicalize().expect("resolved source directory");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("first", "src/App.vue")
    }));
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            path,
            reason: PreviewSourceUnavailableReason::Other
        }) if path == resolved_source
    ));
}

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_CONTENT: &str = "first revision\n";
const SECOND_CONTENT: &str = "active revision\n";
const REGISTRATION_REFUSED: &str = "registration refused";
const MONITOR_TEST_DEADLINE: Duration = Duration::from_secs(3);
const MONITOR_TEST_POLL: Duration = Duration::from_millis(20);
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const DEAD_PROCESS_IDENTITY: &str = "{\"pid\":4294967295,\"start_time\":1,\"boot_id\":\"absent\"}";
const PREVIEW_TEST_ENDPOINT: &str = "http://127.0.0.1:3000";
const HTTP_PROBE_OK: u16 = 200;

#[tokio::test]
async fn preview_start_rechecks_the_repository_grant() {
    let data = tempfile::tempdir().expect("preview data");
    let repository_path = data.path().join("repository");
    Repository::init(&repository_path).expect("repository");
    let identity = repository_identity_from_directory(&repository_path).expect("identity");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(identity.clone(), &repository_path, GrantSource::UserDialog)
        .expect("grant");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(store).with_repository_scope(Arc::clone(&scope));
    assert!(scope.remove_repository_grant(identity.as_str()).expect("revoke"));
    let request = StartPreviewRequest {
        repository_path: repository_path.to_str().expect("path").to_owned(),
        identity: PreviewIdentity {
            repository_identity: identity.as_str().to_owned(),
            provider_repository_id: "11111111111111111111111111111111".to_owned(),
            pull_request_id: "22222222222222222222222222222222".to_owned(),
            revision: "a".repeat(PREVIEW_OID_BYTES),
        },
    };
    let error = service.start(request).await.expect_err("revoked repository grant");
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
}

#[tokio::test]
async fn preview_start_reports_a_vanished_granted_repository() {
    let data = tempfile::tempdir().expect("preview data");
    let repository_path = data.path().join("repository");
    Repository::init(&repository_path).expect("repository");
    let identity = repository_identity_from_directory(&repository_path).expect("identity");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(identity.clone(), &repository_path, GrantSource::UserDialog)
        .expect("grant");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(store).with_repository_scope(scope);
    let request = StartPreviewRequest {
        repository_path: repository_path.to_str().expect("path").to_owned(),
        identity: PreviewIdentity {
            repository_identity: identity.as_str().to_owned(),
            provider_repository_id: "11111111111111111111111111111111".to_owned(),
            pull_request_id: "22222222222222222222222222222222".to_owned(),
            revision: "a".repeat(PREVIEW_OID_BYTES),
        },
    };
    std::fs::remove_dir_all(&repository_path).expect("remove repository");
    let error = service.start(request).await.expect_err("missing repository error");
    assert!(
        matches!(&error, Error::RepositoryPathUnavailable { path } if path == &repository_path)
    );
    assert!(error.to_string().contains(repository_path.to_str().expect("repository path")));
}

#[test]
fn local_approval_is_bound_to_the_current_proposal_digest() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(Arc::clone(&store));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    let first = proposal();
    put_proposal(&store, identity.clone(), first.clone()).expect("first proposal");
    assert!(
        service
            .settings(identity.clone())
            .expect("settings")
            .expect("proposal")
            .local_authorization
            .is_none()
    );
    service.approve(identity.clone(), first.digest().expect("digest")).expect("approve");
    let approved = service.settings(identity.clone()).expect("settings").expect("proposal");
    assert_eq!(
        approved.local_authorization.expect("authorization").proposal_sha256,
        first.digest().expect("digest")
    );
    let mut changed = first;
    changed.start.args.push("dev".to_owned());
    put_proposal(&store, identity.clone(), changed).expect("changed proposal");
    assert!(
        service
            .settings(identity)
            .expect("settings")
            .expect("proposal")
            .local_authorization
            .is_none()
    );
}

#[test]
fn approval_refuses_a_proposal_saved_after_the_reviewer_read_it() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(Arc::clone(&store));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    let first = proposal();
    put_proposal(&store, identity.clone(), first).expect("first proposal");
    let reviewed_digest =
        service.settings(identity.clone()).expect("settings").expect("proposal").proposal_sha256;
    let mut second = proposal();
    second.start.args.push("changed".to_owned());
    put_proposal(&store, identity.clone(), second.clone()).expect("second proposal");

    let rejected = service.approve(identity.clone(), reviewed_digest);
    assert!(matches!(rejected, Err(shared_errors::Error::PreviewProposalStale)));
    let stored = service.settings(identity).expect("settings").expect("proposal");
    assert_eq!(stored.proposal, second);
    assert!(stored.local_authorization.is_none());
}

const SINGLE_PREVIEW_SESSION: usize = 1;

fn commit(repository: &Repository, root: &Path, content: &str) -> git2::Oid {
    let file = root.join("web/index.html");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("web directory");
    std::fs::write(&file, content).expect("worktree content");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("web/index.html")).expect("stage");
    if root.join("web/src/Card.vue").is_file() {
        index.add_path(Path::new("web/src/Card.vue")).expect("stage Vue source");
    }
    let tree_id = index.write_tree().expect("tree id");
    index.write().expect("index write");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    match parent {
        Some(parent) => repository
            .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[&parent])
            .expect("commit"),
        None => repository
            .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[])
            .expect("commit"),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: 3000, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: Vec::new(),
    }
}

fn put_proposal(
    store: &store::SqlStore,
    identity: PreviewIdentity,
    proposal: PreviewProposal,
) -> shared_errors::Result<()> {
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    let expected =
        store.get_preview_settings(identity.clone())?.map(|settings| settings.proposal_sha256);
    store.put_preview_layers(identity, layers, proposal, expected)
}

fn begin_authorized_session(store: &store::SqlStore, identity: PreviewIdentity) -> PreviewSession {
    let proposal = proposal();
    put_proposal(store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    store.begin_preview_session(identity).expect("begin")
}

#[test]
fn host_preview_capacity_counts_preparing_and_installing_sessions() {
    let data = tempfile::tempdir().expect("app data");
    let store = open_app_sql_store(data.path()).expect("store");
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "request".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let session = begin_authorized_session(&store, identity.clone());
    assert_eq!(
        workspace_runtime::preview::active_preview_session_count(&store).expect("count"),
        SINGLE_PREVIEW_SESSION
    );
    store
        .advance_preview_session(
            identity,
            session.generation,
            PreviewPhase::Installing,
            None,
            None,
            false,
        )
        .expect("installing");
    assert_eq!(
        workspace_runtime::preview::active_preview_session_count(&store).expect("count"),
        SINGLE_PREVIEW_SESSION
    );
}

#[test]
fn peer_preview_reads_do_not_recover_or_stop_an_owned_session() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "request".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let session = begin_authorized_session(&store, identity.clone());
    let peer = PreviewService::peer(Arc::clone(&store));
    assert_eq!(
        peer.session(identity.clone()).expect("peer status"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
    );
    assert_eq!(
        peer.stop(identity.clone(), session.generation).expect("peer stop"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
    );
    let persisted = store.get_preview_session(identity).expect("stored session").expect("session");
    assert_eq!(persisted.phase, PreviewPhase::Preparing);
    assert_eq!(persisted.generation, session.generation);
}

#[tokio::test]
async fn preview_open_without_resources_preserves_authorization_and_foreign_owner_refusal() {
    let (fixture, generation) =
        running_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new())).await;
    let service = PreviewService::from_resources(
        Arc::clone(&fixture.store),
        fixture._data.path(),
        None,
        Arc::new(InstalledGuestLayers),
    );
    let common = git_engine::repository_metadata(&fixture.request.repository_path)
        .unwrap()
        .common()
        .to_path_buf();
    let expected_preconditions = service.preflight().await.unwrap();
    assert!(expected_preconditions.contains(&PreviewUnavailable::Sidecars));
    let opened = service
        .open_review(
            Path::new(&common),
            &fixture.request.repository_path,
            &fixture.identity.pull_request_id,
            &fixture.identity.revision,
        )
        .await
        .unwrap();
    let workspace_runtime::preview::PreviewReview::Opened(opened) = opened else {
        panic!("preflight hid the running preview");
    };
    assert!(opened.settings.unwrap().local_authorization.is_some());
    assert_eq!(
        opened.session,
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
    );
    assert_eq!(opened.preconditions, expected_preconditions);
    fixture.service.stop(fixture.identity, generation).unwrap();
}

#[test]
fn preview_workspace_uses_exact_detached_revision_without_switching_active_checkout() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let active = commit(&repository, directory.path(), SECOND_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal(),
    )
    .expect("workspace");
    assert!(!workspace.path().join(".git").exists());
    assert_eq!(repository.worktrees().expect("worktrees").len(), 0);
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("web/index.html")).expect("reviewed file"),
        FIRST_CONTENT
    );
    assert_eq!(repository.head().expect("active head").target(), Some(active));
    assert_eq!(
        std::fs::read_to_string(directory.path().join("web/index.html")).expect("active file"),
        SECOND_CONTENT
    );
    workspace.remove().expect("cleanup");
}

#[test]
fn preview_snapshot_rejects_lfs_pointer_without_fetching_host_credentials() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(
        &repository,
        directory.path(),
        "version https://git-lfs.github.com/spec/v1\noid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize 5\n",
    );
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn preview_snapshot_rejects_symlink_to_host_path() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let web = directory.path().join("web");
    std::fs::create_dir_all(&web).expect("web");
    symlink("../../host-secret", web.join("index.html")).expect("symlink");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("web/index.html")).expect("stage");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let revision = repository
        .commit(Some("HEAD"), &signature, &signature, "symlink", &tree, &[])
        .expect("commit");
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn missing_recovery_repository_preserves_the_error() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let broken_identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let healthy_identity = PreviewIdentity {
        repository_identity: "directory:3:4".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "33333333333333333333333333333333".to_owned(),
        revision: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
    };
    let broken_session = begin_authorized_session(&store, broken_identity.clone());
    store
        .record_preview_workspace(
            broken_identity.clone(),
            broken_session.generation,
            "/missing/gitvane/repository/.git".to_owned(),
            "check-0123456789abcdef0123456789abcdef".to_owned(),
            std::env::temp_dir()
                .join(git_engine::LOCAL_CHECK_WORKTREE_ROOT_PREFIX)
                .join("check-0123456789abcdef0123456789abcdef")
                .to_str()
                .expect("managed path")
                .to_owned(),
        )
        .expect("record");
    begin_authorized_session(&store, healthy_identity.clone());
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(broken_identity.clone()).expect("broken outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    let broken_logs =
        store.get_preview_session(broken_identity).expect("load").expect("session").logs;
    assert!(String::from_utf8_lossy(&broken_logs).contains("/missing/gitvane/repository/.git"));
    assert!(service.session(healthy_identity.clone()).is_ok());
    assert_eq!(
        store.get_preview_session(healthy_identity).expect("load").expect("session").phase,
        PreviewPhase::Stopped
    );
}

#[test]
fn startup_recovers_the_registered_preview_snapshot() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal,
    )
    .expect("workspace");
    let path = workspace.path().to_path_buf();
    store
        .record_preview_snapshot(
            identity.clone(),
            session.generation,
            path.to_str().expect("path").to_owned(),
        )
        .expect("record");
    std::mem::forget(workspace);
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
    let service = PreviewService::new(Arc::clone(&store));
    assert!(!path.exists());
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
    assert!(store.list_preview_recovery_snapshots().expect("pending").is_empty());
    assert_eq!(
        service.session(identity).expect("outcome"),
        PreviewSessionOutcome::Session(shared_types::preview::PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            cleanup_error: false,
            connection: shared_types::preview::PreviewConnection::Disconnected,
            guest_running: Some(false),
            snapshot_residue: Some(false),
            ..session
        })
    );
}

struct FakeGuestState {
    stopped: usize,
    refuse_stop: bool,
    guest_running_on_refusal: bool,
    exited: bool,
}

struct FakeGuest {
    state: Mutex<FakeGuestState>,
}

impl FakeGuest {
    fn new() -> Self {
        Self {
            state: Mutex::new(FakeGuestState {
                stopped: 0,
                refuse_stop: false,
                guest_running_on_refusal: true,
                exited: false,
            }),
        }
    }
}

impl PreviewGuest for FakeGuest {
    fn endpoint(&self) -> Option<String> {
        Some(PREVIEW_TEST_ENDPOINT.to_owned())
    }

    fn bootstrap_url(&self) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn probe_route(&self, _route: &str) -> shared_errors::Result<u16> {
        Ok(HTTP_PROBE_OK)
    }

    fn stop(&self) -> PreviewGuestStop {
        let mut state = self.state.lock().expect("guest state");
        state.stopped += 1;
        if state.refuse_stop {
            PreviewGuestStop::Residue { guest_running: state.guest_running_on_refusal }
        } else {
            PreviewGuestStop::Stopped
        }
    }

    fn wait(&self) -> shared_errors::Result<Option<()>> {
        Ok(self.state.lock().expect("guest state").exited.then_some(()))
    }

    fn logs(&self) -> shared_errors::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

struct RealProcessGuest {
    child: Mutex<std::process::Child>,
}

impl RealProcessGuest {
    fn new() -> Self {
        let child = std::process::Command::new("sh")
            .arg("-c")
            .arg("exit 1")
            .spawn()
            .expect("spawn guest process");
        Self { child: Mutex::new(child) }
    }
}

impl PreviewGuest for RealProcessGuest {
    fn endpoint(&self) -> Option<String> {
        Some(PREVIEW_TEST_ENDPOINT.to_owned())
    }

    fn bootstrap_url(&self) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn probe_route(&self, _route: &str) -> shared_errors::Result<u16> {
        Ok(HTTP_PROBE_OK)
    }

    fn stop(&self) -> PreviewGuestStop {
        PreviewGuestStop::Stopped
    }

    fn wait(&self) -> shared_errors::Result<Option<()>> {
        let mut child =
            self.child.lock().map_err(|_| Error::Ipc { detail: "guest lock".to_owned() })?;
        match child.wait() {
            Ok(status) if status.success() => Ok(Some(())),
            Ok(_) => Err(Error::MicroVmFailed {
                stage: shared_errors::MicroVmStage::Stream,
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .map_err(|_| Error::Ipc { detail: "session id".to_owned() })?,
                cause: None,
            }),
            Err(error) => Err(Error::Ipc { detail: error.to_string() }),
        }
    }

    fn logs(&self) -> shared_errors::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

struct LaunchGate {
    entered: AtomicBool,
    released: Mutex<bool>,
    signal: Condvar,
}

impl LaunchGate {
    fn new() -> Self {
        Self {
            entered: AtomicBool::new(false),
            released: Mutex::new(false),
            signal: Condvar::new(),
        }
    }

    fn release(&self) {
        *self.released.lock().expect("gate") = true;
        self.signal.notify_all();
    }
}

struct PreviewLaunchRecord {
    snapshot_path: PathBuf,
    image: String,
    toolchain: String,
    install: PreviewCommand,
    start: PreviewCommand,
    readiness: PreviewReadiness,
    limits: PreviewGuestLimits,
}

struct FakeLauncher {
    guest: Arc<FakeGuest>,
    override_guest: Option<Arc<dyn PreviewGuest>>,
    launches: Mutex<Vec<PreviewLaunchRecord>>,
    teardown_after_record: AtomicBool,
    refuse_recovery: AtomicBool,
    recovered_with_snapshot: Mutex<Vec<bool>>,
    record_ownership: AtomicBool,
    gate: Option<Arc<LaunchGate>>,
}

impl FakeLauncher {
    fn new() -> Self {
        Self {
            guest: Arc::new(FakeGuest::new()),
            override_guest: None,
            launches: Mutex::new(Vec::new()),
            teardown_after_record: AtomicBool::new(false),
            refuse_recovery: AtomicBool::new(false),
            recovered_with_snapshot: Mutex::new(Vec::new()),
            record_ownership: AtomicBool::new(false),
            gate: None,
        }
    }

    fn with_guest(guest: Arc<dyn PreviewGuest>) -> Self {
        Self { override_guest: Some(guest), ..Self::new() }
    }
}

impl PreviewGuestLauncher for FakeLauncher {
    fn managed_image(&self, _toolchain: &str) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn launch(
        &self,
        request: PreviewLaunchRequest<'_>,
        record: &dyn Fn(agents::microvm::preview::PreviewVmOwnership) -> shared_errors::Result<()>,
    ) -> shared_errors::Result<Arc<dyn PreviewGuest>> {
        let PreviewLaunchRequest {
            snapshot_path,
            image,
            toolchain,
            install,
            start,
            readiness,
            limits,
            ..
        } = request;
        if self.record_ownership.load(Ordering::SeqCst) {
            let root = snapshot_path.parent().expect("snapshot root");
            let ownership = agents::microvm::preview::PreviewVmOwnership {
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .expect("session id"),
                share_path: root.join(format!("gitvane-preview-{VM_SESSION_ID}")),
                scratch_path: root.join(VM_SESSION_ID).join("scratch.raw"),
                liveness: GuestLiveness::Unknown,
                launched: false,
            };
            record(ownership.clone())?;
            if self.teardown_after_record.load(Ordering::SeqCst) {
                std::fs::create_dir(&ownership.share_path).expect("VM share");
                record(agents::microvm::preview::PreviewVmOwnership {
                    liveness: GuestLiveness::ProcessIdentity(DEAD_PROCESS_IDENTITY.to_owned()),
                    launched: true,
                    ..ownership.clone()
                })?;
            }
        }
        self.launches.lock().expect("launches").push(PreviewLaunchRecord {
            snapshot_path: snapshot_path.to_path_buf(),
            image: image.to_owned(),
            toolchain: toolchain.to_owned(),
            install: install.clone(),
            start: start.clone(),
            readiness: readiness.clone(),
            limits,
        });
        if let Some(gate) = &self.gate {
            gate.entered.store(true, Ordering::SeqCst);
            let mut released = gate.released.lock().expect("gate");
            while !*released {
                released = gate.signal.wait(released).expect("wait");
            }
        }
        if self.teardown_after_record.load(Ordering::SeqCst) {
            return Err(shared_errors::Error::MicroVmTeardown {
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .expect("session id"),
                residue: vec![shared_errors::TeardownResidue {
                    kind: shared_errors::microvm::ResidueKind::VmProcess,
                    identifier: VM_SESSION_ID.to_owned(),
                }],
            });
        }
        match &self.override_guest {
            Some(guest) => Ok(Arc::clone(guest)),
            None => Ok(Arc::clone(&self.guest) as Arc<dyn PreviewGuest>),
        }
    }

    fn recover(
        &self,
        ownership: &agents::microvm::preview::PreviewVmOwnership,
    ) -> shared_errors::Result<()> {
        if !self.teardown_after_record.load(Ordering::SeqCst) {
            if ownership.share_path.exists() || ownership.scratch_path.exists() {
                return agents::microvm::preview::recover_preview_vm(ownership);
            }
            assert!(!ownership.share_path.exists());
            assert!(!ownership.scratch_path.exists());
            return Ok(());
        }
        self.recovered_with_snapshot
            .lock()
            .expect("recovery calls")
            .push(ownership.share_path.parent().expect("snapshot").exists());
        if self.refuse_recovery.load(Ordering::SeqCst) {
            return Err(shared_errors::Error::Validation {
                reason: REGISTRATION_REFUSED.to_owned(),
            });
        }
        if ownership.share_path.exists() {
            std::fs::remove_dir_all(&ownership.share_path).expect("remove VM share");
        }
        Ok(())
    }
}

struct FakeClock {
    time: Mutex<Instant>,
}

impl FakeClock {
    fn new() -> Self {
        Self { time: Mutex::new(Instant::now()) }
    }
}

impl PreviewClock for FakeClock {
    fn now(&self) -> Instant {
        *self.time.lock().expect("clock")
    }
}

struct InstalledGuestLayers;

impl PreviewGuestLayers for InstalledGuestLayers {
    fn ensure<'a>(&'a self, _layers: &'a [&'static str]) -> GuestLayerProvision<'a> {
        Box::pin(async { Ok(()) })
    }
}

struct LaunchFixture {
    _repository: tempfile::TempDir,
    _data: tempfile::TempDir,
    service: Arc<PreviewService>,
    store: Arc<store::SqlStore>,
    identity: PreviewIdentity,
    request: shared_types::preview::StartPreviewRequest,
}

fn run_blocking<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("seed runtime")
                    .block_on(future)
            })
            .join()
            .expect("seed thread")
    })
}

fn seed_preview_rows(
    store: &store::SqlStore,
    local: store::RepositoryRecord,
    account: store::ProviderAccountRecord,
    provider: store::ProviderRepositoryRecord,
    pull_request: store::PullRequestRecord,
) {
    run_blocking(async {
        store.upsert_repository(local.clone()).await.expect("repository row");
        store.upsert_provider_account(account).await.expect("account row");
        store.upsert_provider_repository(provider.clone()).await.expect("provider row");
        store.upsert_pull_request(pull_request).await.expect("pull request row");
        store.persist_repository_provider_link(local, provider, 1).await.expect("link");
    });
}

fn launch_fixture(launcher: Arc<FakeLauncher>, clock: Arc<FakeClock>) -> LaunchFixture {
    launch_fixture_with_configuration(launcher, clock, true)
}

fn launch_fixture_with_configuration(
    launcher: Arc<FakeLauncher>,
    clock: Arc<FakeClock>,
    configure: bool,
) -> LaunchFixture {
    let configured = proposal();
    let directory = tempfile::tempdir().expect("repository directory");
    let repository = Repository::init(directory.path()).expect("repository");
    std::fs::create_dir_all(directory.path().join("web/src")).expect("Vue source directory");
    std::fs::write(directory.path().join("web/src/Card.vue"), "component").expect("Vue source");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let common = git_engine::repository_identity(directory.path().to_str().expect("path"))
        .expect("common repository");
    let repository_identity =
        shared_types::RepositoryIdentity::from_directory(&common).expect("repository identity");
    let repository_id =
        store::RecordId::parse(&"11".repeat(store::RECORD_ID_LENGTH / 2)).expect("repository id");
    let account_id =
        store::RecordId::parse(&"22".repeat(store::RECORD_ID_LENGTH / 2)).expect("account id");
    let provider_id =
        store::RecordId::parse(&"33".repeat(store::RECORD_ID_LENGTH / 2)).expect("provider id");
    let pull_id =
        store::RecordId::parse(&"44".repeat(store::RECORD_ID_LENGTH / 2)).expect("pull request id");
    let local = store::RepositoryRecord {
        id: repository_id,
        canonical_git_dir: store::LocalDirectoryPath::parse(common.to_str().expect("common path"))
            .expect("local path"),
        display_name: "preview fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "fixture-account".to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:github.com/ngg")
            .expect("credential reference"),
        login: Some("fixture".to_owned()),
    };
    let provider = store::ProviderRepositoryRecord {
        id: provider_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "fixture-repository".to_owned(),
        display_name: "fixture/repository".to_owned(),
        full_path: "fixture/repository".to_owned(),
    };
    let pull_request = store::PullRequestRecord {
        id: pull_id.clone(),
        provider_repository_id: provider_id.clone(),
        remote_pull_request_id: "fixture-pr".to_owned(),
        number: 1,
        title: "preview fixture".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(&revision.to_string()).expect("head oid"),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    seed_preview_rows(&store, local, account, provider, pull_request);
    let identity = PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: revision.to_string(),
    };
    let service = Arc::new(PreviewService::with_launcher_and_clock(
        Arc::clone(&store),
        launcher.clone(),
        clock,
        Arc::new(InstalledGuestLayers),
    ));
    if configure {
        service
            .save_proposals(
                identity.clone(),
                vec![PreviewProposalLayer {
                    scope: ConfigurationScope::Repository,
                    proposal: configured.clone(),
                }],
                shared_types::repository_configuration::ResolutionContext {
                    branch_name: Some(
                        repository.head().expect("head").shorthand().expect("branch").to_owned(),
                    ),
                    worktree_identity: Some(
                        shared_types::RepositoryIdentity::from_directory(directory.path())
                            .expect("worktree identity")
                            .as_str()
                            .to_owned(),
                    ),
                },
                None,
            )
            .expect("proposal");
        service
            .authorize(
                identity.clone(),
                shared_types::preview::PreviewLocalAuthorization {
                    proposal_sha256: configured.digest().expect("digest"),
                    secret_refs: Vec::new(),
                    allowed_requirements: Vec::new(),
                },
            )
            .expect("authorization");
    }
    let request = shared_types::preview::StartPreviewRequest {
        repository_path: directory.path().to_str().expect("path").to_owned(),
        identity: identity.clone(),
    };
    LaunchFixture { _repository: directory, _data: data, service, store, identity, request }
}

async fn running_fixture(
    launcher: Arc<FakeLauncher>,
    clock: Arc<FakeClock>,
) -> (LaunchFixture, u64) {
    let fixture = launch_fixture(launcher, clock);
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    let shared_types::preview::PreviewStartOutcome::Session(session) = outcome else {
        panic!("expected running session");
    };
    assert_eq!(session.phase, PreviewPhase::Running);
    assert_eq!(session.endpoint.as_deref(), Some("http://127.0.0.1:3000"));
    (fixture, session.generation)
}

#[tokio::test]
async fn preview_launch_receives_authorized_image_toolchain_commands_and_limits() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    {
        let launches = launcher.launches.lock().expect("launches");
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].image, IMAGE);
        assert_eq!(launches[0].toolchain, proposal().toolchain);
        assert_eq!(launches[0].install, proposal().install);
        assert_eq!(launches[0].start, proposal().start);
        assert_eq!(launches[0].readiness, proposal().readiness);
        assert_eq!(launches[0].limits, PreviewGuestLimits::default());
    }
    fixture.service.stop(fixture.identity, generation).expect("stop");
}

#[tokio::test]
async fn explicit_preview_stop_stops_guest_before_snapshot_removal() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    assert!(snapshot.exists());
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity, generation).expect("stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(stopped.guest_running, Some(false));
    assert_eq!(stopped.endpoint, None);
    assert_eq!(stopped.snapshot_residue, Some(false));
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    assert!(!snapshot.exists());
}

#[tokio::test]
async fn peer_stop_by_session_id_reaches_live_owner_and_stops_guest() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.record_ownership.store(true, Ordering::SeqCst);
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = {
        let launches = launcher.launches.lock().expect("launches");
        assert!(!launches.is_empty());
        launches[0].snapshot_path.parent().expect("snapshot").to_path_buf()
    };
    let store = Arc::new(store::open_peer_sql_store(fixture._data.path()).expect("peer store"));
    assert_eq!(
        store
            .get_durable_preview_session_by_id(VM_SESSION_ID.to_owned())
            .expect("VM session")
            .expect("record")
            .session
            .generation,
        generation
    );
    let peer = PreviewService::peer(Arc::clone(&store));
    let PreviewSessionOutcome::Session(queued) =
        peer.stop_by_session_id(VM_SESSION_ID).expect("request stop")
    else {
        panic!("stop request unavailable");
    };
    assert_eq!(queued.phase, PreviewPhase::Running);
    assert!(
        store
            .get_durable_preview_session(fixture.identity.clone())
            .expect("request")
            .expect("record")
            .stop_requested
    );
    let settled = tokio::time::timeout(MONITOR_TEST_DEADLINE, async {
        loop {
            let current = store
                .get_preview_session(fixture.identity.clone())
                .expect("session")
                .expect("record");
            if current.phase == PreviewPhase::Stopped {
                break current;
            }
            tokio::time::sleep(MONITOR_TEST_POLL).await;
        }
    })
    .await
    .expect("owner stopped guest");
    assert_eq!(settled.stop_reason, Some(PreviewStopReason::Cancelled));
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    assert!(!snapshot.exists());
}

#[tokio::test]
async fn crashed_preview_fails_and_tears_down_guest_and_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, _) = running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    launcher.guest.state.lock().expect("guest").exited = true;
    let PreviewSessionOutcome::Session(failed) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.failure, Some(shared_types::preview::PreviewFailure::Guest));
    assert!(!snapshot.exists());
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
}

#[tokio::test]
async fn guest_process_error_on_start_ends_session_failed_and_stops_guest() {
    let launcher = Arc::new(FakeLauncher::with_guest(Arc::new(RealProcessGuest::new())));
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    assert!(matches!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::GuestRuntime)));
    let session = fixture
        .store
        .get_preview_session(fixture.identity.clone())
        .expect("session")
        .expect("record");
    assert_eq!(session.phase, PreviewPhase::Failed);
    assert_eq!(session.failure, Some(shared_types::preview::PreviewFailure::Guest));
    assert!(!String::from_utf8_lossy(&session.logs).is_empty());
}

#[tokio::test]
async fn refused_guest_stop_reports_running_guest_and_snapshot_residue() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    launcher.guest.state.lock().expect("guest").refuse_stop = true;
    let PreviewSessionOutcome::Session(failed) =
        fixture.service.stop(fixture.identity.clone(), generation).expect("stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.guest_running, Some(true));
    assert_eq!(failed.snapshot_residue, Some(true));
    assert!(snapshot.exists());
    {
        let mut guest = launcher.guest.state.lock().expect("guest");
        guest.guest_running_on_refusal = false;
    }
    let PreviewSessionOutcome::Session(residue) =
        fixture.service.stop(fixture.identity.clone(), generation).expect("residue stop")
    else {
        panic!("residue unavailable");
    };
    assert_eq!(residue.guest_running, Some(false));
    assert_eq!(residue.snapshot_residue, Some(true));
    assert!(snapshot.exists());
    let PreviewSessionOutcome::Session(polled) =
        fixture.service.session(fixture.identity.clone()).expect("poll after residue")
    else {
        panic!("poll unavailable");
    };
    assert_eq!(polled.guest_running, Some(false));
    assert_eq!(polled.snapshot_residue, Some(true));
    assert_eq!(polled.phase, PreviewPhase::Failed);
    launcher.guest.state.lock().expect("guest").refuse_stop = false;
    fixture.service.stop(fixture.identity, generation).expect("retry stop");
    assert!(!snapshot.exists());
}

#[tokio::test]
async fn launch_teardown_retry_stops_recorded_vm_before_removing_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.record_ownership.store(true, Ordering::SeqCst);
    launcher.teardown_after_record.store(true, Ordering::SeqCst);
    launcher.refuse_recovery.store(true, Ordering::SeqCst);
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    assert!(matches!(
        fixture.service.start(fixture.request.clone()).await,
        Err(Error::MicroVmTeardown { .. })
    ));
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    let share = snapshot.join(format!("gitvane-preview-{VM_SESSION_ID}"));
    let store = store::open_peer_sql_store(fixture._data.path()).expect("store");
    let failed = store
        .get_preview_session(fixture.identity.clone())
        .expect("stored session")
        .expect("session");
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert!(failed.cleanup_error);
    assert!(snapshot.exists());
    assert!(share.exists());
    let pending = store.list_preview_recovery_vms().expect("VM records");
    assert_eq!(pending.len(), 1);
    let snapshots = store.list_preview_recovery_snapshots().expect("snapshot records");
    assert_eq!(snapshots.len(), 1);

    launcher.refuse_recovery.store(false, Ordering::SeqCst);
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity.clone(), failed.generation).expect("retry stop")
    else {
        panic!("retry unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert!(!stopped.cleanup_error);
    assert_eq!(stopped.guest_running, Some(false));
    assert_eq!(stopped.snapshot_residue, Some(false));
    assert!(!share.exists());
    assert!(!snapshot.exists());
    let calls = launcher.recovered_with_snapshot.lock().expect("recovery calls");
    assert!(calls.len() >= 2);
    assert!(calls.iter().all(|snapshot_was_present| *snapshot_was_present));
    assert_eq!(store.list_preview_recovery_vms().expect("remaining VMs").len(), 0);
    assert_eq!(store.list_preview_recovery_snapshots().expect("remaining snapshots").len(), 0);
}

#[tokio::test]
async fn cancellation_while_guest_is_starting_stops_it_and_removes_snapshot() {
    let gate = Arc::new(LaunchGate::new());
    let mut fake = FakeLauncher::new();
    fake.gate = Some(Arc::clone(&gate));
    let launcher = Arc::new(fake);
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let service = Arc::clone(&fixture.service);
    let request = fixture.request.clone();
    let start = tokio::spawn(async move { service.start(request).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !gate.entered.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("launch entered");
    let current = fixture.service.session(fixture.identity.clone()).expect("session");
    let PreviewSessionOutcome::Session(current) = current else { panic!("session unavailable") };
    assert_eq!(current.phase, PreviewPhase::Starting);
    fixture.service.stop(fixture.identity.clone(), current.generation).expect("cancel");
    gate.release();
    let outcome = start.await.expect("task").expect("outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Session)
    );
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    let launches = launcher.launches.lock().expect("launches");
    assert_eq!(launches.len(), 1);
    assert!(!launches[0].snapshot_path.parent().expect("snapshot").exists());
}

struct BundleImageLauncher {
    root: PathBuf,
}

impl PreviewGuestLauncher for BundleImageLauncher {
    fn preflight(&self) -> shared_errors::Result<Vec<PreviewUnavailable>> {
        self.managed_images()?;
        Ok(Vec::new())
    }

    fn managed_images(
        &self,
    ) -> shared_errors::Result<std::collections::BTreeMap<&'static str, String>> {
        workspace_runtime::agent_run_microvm::MicroVmBundle::locate(&self.root, &self.root)?
            .replaceable_preview_launcher()
            .managed_images()
    }

    fn launch(
        &self,
        _request: PreviewLaunchRequest<'_>,
        _record: &dyn Fn(agents::microvm::preview::PreviewVmOwnership) -> shared_errors::Result<()>,
    ) -> shared_errors::Result<Arc<dyn PreviewGuest>> {
        unreachable!()
    }
}

#[tokio::test]
async fn preview_configuration_offers_install_for_a_corrupt_image() {
    let fixture = launch_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
    std::fs::create_dir(fixture._data.path().join("guest-image")).unwrap();
    std::fs::write(fixture._data.path().join("guest-image/manifest.json"), []).unwrap();
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&fixture.store),
        Arc::new(BundleImageLauncher { root: fixture._data.path().to_path_buf() }),
        Arc::new(FakeClock::new()),
        Arc::new(InstalledGuestLayers),
    );
    let outcome = service
        .read_configuration(&fixture.request.repository_path, &fixture.identity, false)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::GuestImageInvalid)
    );
}

#[tokio::test]
async fn preview_open_retains_the_preflight_error_alongside_open_data() {
    let fixture = launch_fixture_with_configuration(
        Arc::new(FakeLauncher::new()),
        Arc::new(FakeClock::new()),
        false,
    );
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&fixture.store),
        Arc::new(BundleImageLauncher { root: fixture._data.path().to_path_buf() }),
        Arc::new(FakeClock::new()),
        Arc::new(InstalledGuestLayers),
    );
    let expected = service.preflight().await.unwrap_err();
    let common = git_engine::repository_metadata(&fixture.request.repository_path).unwrap();
    let opened = service
        .open_review(
            common.common(),
            &fixture.request.repository_path,
            &fixture.identity.pull_request_id,
            &fixture.identity.revision,
        )
        .await
        .unwrap();
    let workspace_runtime::preview::PreviewReview::Opened(opened) = opened else {
        panic!("review unavailable");
    };
    assert_eq!(opened.identity, fixture.identity);
    assert!(opened.settings.is_none());
    assert_eq!(opened.session, PreviewSessionOutcome::Absent);
    let error = opened.preflight_error.unwrap();
    assert_eq!(error.code(), expected.code());
    assert_eq!(error.class(), expected.class());
    assert_eq!(error.to_string(), expected.to_string());
}

#[tokio::test]
async fn preview_identity_preserves_removed_directory_cause_and_validates_external_id() {
    let data = tempfile::tempdir().expect("data");
    let repository = data.path().join("repository");
    std::fs::create_dir(&repository).expect("repository directory");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::peer(store);
    std::fs::remove_dir(&repository).expect("remove repository");
    let cause = match shared_types::RepositoryIdentity::from_directory(&repository)
        .expect_err("missing directory")
    {
        shared_types::RepositoryIdentityError::Metadata { detail, .. } => detail,
        error => panic!("expected metadata fault: {error:?}"),
    };
    let error = service
        .resolve_identity(&repository, VM_SESSION_ID, ADAPTER_REVISION)
        .await
        .expect_err("repository read error");
    assert!(matches!(&error, Error::Repo { path: Some(path), detail, .. }
        if path == &repository && detail == &cause));
    assert_eq!(error.to_string().matches(cause.as_str()).count(), 1);
    let error = service
        .resolve_identity(&repository, "invalid-id", ADAPTER_REVISION)
        .await
        .expect_err("invalid external id");
    assert!(matches!(error, Error::Validation { reason } if reason.contains("invalid-id")));
}

#[test]
fn adapter_rechecking_root_preserves_a_new_symlink_loop_cause() {
    let data = adapter_root();
    let root = data.path().join("revision");
    std::fs::create_dir(&root).expect("revision root");
    std::fs::write(root.join("App.vue"), "component").expect("source");
    let mut state = PreviewAdapterState::new(root.clone());
    state.source_paths(&["App.vue".to_owned()]).expect("initial source");
    std::fs::rename(&root, data.path().join("retained")).expect("retain root");
    symlink("revision", &root).expect("looping root");
    let error = state.source_paths(&["App.vue".to_owned()]).expect_err("root read error");
    assert!(matches!(error, Error::PreviewSourceUnavailable {
        path, reason: PreviewSourceUnavailableReason::Other,
    } if path == root));
    assert!(data.path().join("retained/App.vue").exists());
}
