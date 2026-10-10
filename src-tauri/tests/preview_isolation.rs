use std::{
    fs,
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex},
    task::{Context, Waker},
};

use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::repository_scope;
use ngg::preview_commands::{
    PREVIEW_WEBVIEW_LABEL_PREFIX, PreviewBounds, PreviewOpenRegistry, PreviewSessionKey,
    PreviewWebviewOwner, PreviewWebviews, await_preview_installation, clamp_preview_bounds,
    get_preview_session, preview_adapter_ack_script, preview_adapter_epoch_script,
    preview_adapter_navigation_payload, preview_focus_script, preview_identity_repository_error,
    preview_installation_is_current, preview_navigation_allowed, preview_repository_admission,
    preview_route_probe_availability, preview_route_url, preview_session_is_live,
    preview_session_key, preview_source_paths_script, preview_start_admission,
    read_preview_configuration_source, receive_preview_adapter_navigation, start_preview,
    stop_preview, validate_preview_start_request,
};
use shared_types::preview::{
    PREVIEW_ADAPTER_PROTOCOL_VERSION, PREVIEW_OID_BYTES, PREVIEW_SCHEMA_VERSION,
    PreviewAdapterStatus, PreviewCapabilities, PreviewCommand, PreviewConfigurationOutcome,
    PreviewConnection, PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization,
    PreviewPhase, PreviewProposal, PreviewProposalLayer, PreviewReadiness, PreviewSession,
    PreviewSessionOutcome, PreviewStartOutcome, PreviewUnavailable, StartPreviewRequest,
};
use shared_types::repository_configuration::ConfigurationScope;
use tauri::Manager;
use workspace_runtime::preview::PreviewService;
use workspace_runtime::preview_adapter::PreviewAdapterState;
use workspace_runtime::repository_scope::{GrantSource, repository_identity_from_directory};

const CAPABILITY_DIRECTORY: &str = "capabilities";
const CAPABILITY_FILE_COUNT: usize = 2;
const MAIN_WEBVIEW: &str = "main";
const REGISTERED_CHILD_COUNT: usize = 1;
const PREVIEW_TEST_IMAGE: &str =
    "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PREVIEW_TEST_PORT: u16 = 3000;

fn stored_preview_session(store: &store::SqlStore, identity: PreviewIdentity) -> PreviewSession {
    let proposal = PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: PREVIEW_TEST_IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: PREVIEW_TEST_PORT, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: Vec::new(),
    };
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    store.put_preview_layers(identity.clone(), layers, proposal.clone(), None).expect("proposal");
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
    store.begin_preview_session(identity).expect("stored session")
}

#[test]
fn preview_start_admission_classifies_repository_loss_by_error_code() {
    for lost in [
        shared_errors::Error::RepositoryPathUnavailable { path: PathBuf::from("/missing") },
        shared_errors::Error::RepositoryNotFound { path: PathBuf::from("/missing") },
    ] {
        assert_eq!(
            preview_start_admission(Err(lost.into())).expect("typed outcome"),
            Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository))
        );
    }
    let unauthorized = ngg::error::IpcError::from(shared_errors::Error::RepositoryNotInSession {
        path: Some(PathBuf::from("/ungranted")),
    });
    let error = preview_start_admission(Err(unauthorized)).expect_err("authorization refusal");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn preview_identity_classifies_repository_loss_by_error_code() {
    for lost in [
        shared_errors::Error::RepositoryPathUnavailable { path: PathBuf::from("/missing") },
        shared_errors::Error::RepositoryNotFound { path: PathBuf::from("/missing") },
    ] {
        assert_eq!(
            preview_identity_repository_error(lost.into()).expect("typed outcome"),
            PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository)
        );
    }
    let unauthorized = ngg::error::IpcError::from(shared_errors::Error::RepositoryNotInSession {
        path: Some(PathBuf::from("/ungranted")),
    });
    let error = preview_identity_repository_error(unauthorized).expect_err("authorization refusal");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[tokio::test]
async fn preview_start_and_configuration_separate_grant_from_vanished_path() {
    let directory = tempfile::tempdir().expect("preview directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let repository = repository.canonicalize().expect("canonical repository");
    repository_scope()
        .grant_repository_identity(
            repository_identity_from_directory(&repository).expect("repository identity"),
            &repository,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("preview store"));
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(PreviewService::new(store))));
    let identity = PreviewIdentity {
        repository_identity: "repository".to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "review".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    let vanished_path = repository.to_str().expect("repository path").to_owned();
    std::fs::remove_dir_all(repository).expect("remove repository");
    let outcome = start_preview(
        StartPreviewRequest { repository_path: vanished_path.clone(), identity: identity.clone() },
        app.state::<Arc<PreviewService>>(),
    )
    .await
    .expect("typed preview start");
    assert_eq!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository));
    let configuration = read_preview_configuration_source(
        vanished_path,
        identity.clone(),
        true,
        app.state::<Arc<PreviewService>>(),
    )
    .await
    .expect("typed preview configuration");
    assert_eq!(
        configuration,
        PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Repository)
    );

    let ungranted = directory.path().join("ungranted");
    git2::Repository::init(&ungranted).expect("ungranted repository");
    let ungranted_path = ungranted.to_str().expect("ungranted path").to_owned();
    let error = start_preview(
        StartPreviewRequest { repository_path: ungranted_path.clone(), identity: identity.clone() },
        app.state::<Arc<PreviewService>>(),
    )
    .await
    .expect_err("ungranted preview start");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    let error = read_preview_configuration_source(
        ungranted_path,
        identity,
        true,
        app.state::<Arc<PreviewService>>(),
    )
    .await
    .expect_err("ungranted preview configuration");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn stale_preview_draft_has_a_distinct_ipc_code() {
    let error = ngg::error::IpcError::from(shared_errors::Error::PreviewDraftStale);
    assert_eq!(error.code, IpcErrorCode::PreviewDraftStale);
    assert_eq!(serde_json::to_value(error.code).expect("code"), "preview_draft_stale");
}

#[test]
fn stale_preview_proposal_has_a_distinct_ipc_code() {
    let error = ngg::error::IpcError::from(shared_errors::Error::PreviewProposalStale);
    assert_eq!(error.code, IpcErrorCode::PreviewProposalStale);
    assert_eq!(serde_json::to_value(error.code).expect("code"), "preview_proposal_stale");
}

#[tokio::test]
async fn preview_session_lookup_refuses_vanished_repository_with_stored_session() {
    let directory = tempfile::tempdir().expect("preview directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let repository = repository.canonicalize().expect("canonical repository");
    let common = git_engine::repository_identity(repository.to_str().expect("path"))
        .expect("common directory");
    let identity = PreviewIdentity {
        repository_identity: shared_types::RepositoryIdentity::from_directory(&common)
            .expect("repository identity")
            .as_str()
            .to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "review".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    repository_scope()
        .grant_repository_identity(
            repository_identity_from_directory(&repository).expect("grant identity"),
            &repository,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("preview store"));
    let session = stored_preview_session(&store, identity.clone());
    store
        .set_preview_session_repository_path(
            identity.clone(),
            session.generation,
            repository.to_str().expect("repository path").to_owned(),
        )
        .expect("record repository path");
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(PreviewService::new(store))));
    assert!(app.manage(PreviewWebviews::default()));
    std::fs::remove_dir_all(repository).expect("remove repository");
    assert_eq!(
        get_preview_session(
            identity,
            app.state::<Arc<PreviewService>>(),
            app.state::<PreviewWebviews>(),
        )
        .await
        .expect("typed lookup"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Repository),
    );
}

#[tokio::test]
async fn preview_session_lookup_uses_recorded_checkout_when_another_worktree_remains() {
    let directory = tempfile::tempdir().expect("preview directory");
    let surviving = directory.path().join("surviving");
    let repository = git2::Repository::init(&surviving).expect("repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("tree lookup");
    let author = git2::Signature::now("Preview", "preview@example.invalid").expect("author");
    repository
        .commit(Some("HEAD"), &author, &author, "initial", &tree, &[])
        .expect("initial commit");
    let vanished = directory.path().join("vanished");
    repository.worktree("vanished", &vanished, None).expect("linked worktree");
    let surviving = surviving.canonicalize().expect("surviving canonical path");
    let vanished = vanished.canonicalize().expect("vanished canonical path");
    let common = git_engine::repository_identity(surviving.to_str().expect("surviving path"))
        .expect("common directory");
    let identity = PreviewIdentity {
        repository_identity: shared_types::RepositoryIdentity::from_directory(&common)
            .expect("repository identity")
            .as_str()
            .to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "review".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    for path in [&surviving, &vanished] {
        repository_scope()
            .grant_repository_identity(
                repository_identity_from_directory(path).expect("grant identity"),
                path,
                GrantSource::UserDialog,
            )
            .expect("repository grant");
    }
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("preview store"));
    let session = stored_preview_session(&store, identity.clone());
    store
        .set_preview_session_repository_path(
            identity.clone(),
            session.generation,
            vanished.to_str().expect("vanished path").to_owned(),
        )
        .expect("record repository path");
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(PreviewService::new(store))));
    assert!(app.manage(PreviewWebviews::default()));
    std::fs::remove_dir_all(&vanished).expect("remove recorded checkout");
    assert!(surviving.exists());
    assert_eq!(
        get_preview_session(
            identity,
            app.state::<Arc<PreviewService>>(),
            app.state::<PreviewWebviews>(),
        )
        .await
        .expect("typed lookup"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Repository),
    );
}

#[tokio::test]
async fn preview_stop_requires_repository_grant_before_stopping_stored_session() {
    let directory = tempfile::tempdir().expect("preview directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let repository = repository.canonicalize().expect("canonical repository");
    let common = git_engine::repository_identity(repository.to_str().expect("path"))
        .expect("common directory");
    let identity = PreviewIdentity {
        repository_identity: shared_types::RepositoryIdentity::from_directory(&common)
            .expect("repository identity")
            .as_str()
            .to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: "review".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("preview store"));
    let session = stored_preview_session(&store, identity.clone());
    store
        .set_preview_session_repository_path(
            identity.clone(),
            session.generation,
            repository.to_str().expect("repository path").to_owned(),
        )
        .expect("record repository path");
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(PreviewService::new(Arc::clone(&store)))));
    assert!(app.manage(PreviewWebviews::default()));
    let before_refusal = store.get_preview_session(identity.clone()).expect("session");
    let error = stop_preview(
        identity.clone(),
        session.generation,
        app.state::<Arc<PreviewService>>(),
        app.state::<PreviewWebviews>(),
    )
    .await
    .expect_err("grant refusal");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    assert_eq!(store.get_preview_session(identity.clone()).expect("session"), before_refusal);
    repository_scope()
        .grant_repository_identity(
            repository_identity_from_directory(&repository).expect("grant identity"),
            &repository,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    std::fs::remove_dir_all(repository).expect("remove repository");
    let authorized = stop_preview(
        identity.clone(),
        session.generation,
        app.state::<Arc<PreviewService>>(),
        app.state::<PreviewWebviews>(),
    )
    .await
    .expect("authorized stop");
    assert_eq!(authorized, PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
}

#[test]
fn preview_route_probe_preserves_typed_failures() {
    let error = preview_route_probe_availability(Err(shared_errors::Error::Validation {
        reason: "route probe failed".to_owned(),
    }))
    .expect_err("route probe error");
    assert_eq!(error.code, IpcErrorCode::Validation);
    assert_eq!(
        preview_route_probe_availability(Ok(None)).expect_err("missing live session").code,
        IpcErrorCode::Refused
    );
}

#[test]
fn preview_repository_admission_only_marks_missing_paths_unavailable() {
    let missing = IpcError::from(shared_errors::Error::RepositoryPathUnavailable {
        path: PathBuf::from("/missing/preview"),
    });
    assert_eq!(preview_repository_admission::<()>(Err(missing)).expect("missing path"), None);
    let validation =
        IpcError::from(shared_errors::Error::Validation { reason: "invalid admission".to_owned() });
    assert_eq!(
        preview_repository_admission::<()>(Err(validation))
            .expect_err("validation must propagate")
            .code,
        IpcErrorCode::Validation
    );
    assert_eq!(preview_repository_admission(Ok(())).expect("admitted"), Some(()));
}

#[test]
fn preview_start_request_validation_is_not_repository_unavailable() {
    let request = StartPreviewRequest {
        repository_path: "relative/path".to_owned(),
        identity: PreviewIdentity {
            repository_identity: "directory:1:2".to_owned(),
            provider_repository_id: "provider_repository:123".to_owned(),
            pull_request_id: "pull_request:123".to_owned(),
            revision: "a".repeat(PREVIEW_OID_BYTES),
        },
    };
    assert_eq!(
        validate_preview_start_request(&request).expect_err("invalid path").code,
        IpcErrorCode::Validation
    );
}

fn capability_files() -> Vec<PathBuf> {
    let mut directories = vec![PathBuf::from(CAPABILITY_DIRECTORY)];
    let mut files = Vec::new();
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).expect("capability directory") {
            let path = entry.expect("capability entry").path();
            if path.is_dir() {
                directories.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

#[test]
fn preview_webview_cannot_inherit_main_webview_capabilities() {
    let files = capability_files();
    assert_eq!(files.len(), CAPABILITY_FILE_COUNT);
    for file in files {
        assert_eq!(file.extension().and_then(|extension| extension.to_str()), Some("json"));
        let capability: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).expect("capability contents"))
                .expect("capability JSON");
        assert!(capability.get("windows").is_none(), "{} grants a whole window", file.display());
        let webviews = capability["webviews"].as_array().expect("webview scope");
        assert_eq!(webviews.len(), 1);
        assert_eq!(webviews[0].as_str(), Some(MAIN_WEBVIEW));
    }
    preview_label_has_no_matching_window_or_webview_capability_glob();
    preview_navigation_accepts_only_the_host_verified_loopback_origin();
    preview_bounds_are_clamped_to_the_main_window();
    preview_session_key_refuses_stale_generation_and_missing_endpoint();
    let webview_source = include_str!("../src/preview_commands.rs");
    let opener = webview_source
        .split_once("pub async fn open_preview_webview(")
        .expect("preview opener")
        .1
        .split_once("pub async fn navigate_preview(")
        .expect("preview navigation")
        .0;
    assert!(webview_source.contains(".on_new_window(|_, _| NewWindowResponse::Deny)"));
    assert!(webview_source.contains(".on_download(|_, _| false)"));
    assert!(webview_source.contains(".bootstrap_url(&key.identity, key.generation)"));
    assert!(webview_source.contains("WebviewUrl::External(blank)"));
    assert!(opener.contains("await_preview_installation(receiver, &webviews.inner"));
    assert!(opener.contains("preview_installation_is_current(&state.open, &key, &label)"));
    assert!(opener.contains("webview.navigate(bootstrap)"));
    #[cfg(target_os = "linux")]
    {
        assert!(webview_source.contains("self.0.inner().connect_permission_request"));
        assert!(opener.contains("install_preview_permission_handler(platform)"));
        assert!(webview_source.contains(
            "register_preview_permission_handler(&WebkitPreviewPermissionPlatform(platform))"
        ));
    }
    #[cfg(target_os = "macos")]
    assert!(
        opener.contains("builder.initialization_script_for_all_frames(PREVIEW_PERMISSION_SCRIPT)")
    );
}

#[test]
fn preview_source_manifest_event_serializes_paths_as_data() {
    let paths = vec!["src/Later\".jsx".to_owned()];
    assert!(!paths.is_empty());
    let script = preview_source_paths_script(&paths, true)
        .expect("source manifest event")
        .expect("refresh dispatches event");
    assert!(script.contains("gitvane-preview-sources"));
    assert!(script.contains(&serde_json::to_string(&paths).expect("JSON paths")));
    assert!(preview_source_paths_script(&paths, false).expect("unchanged manifest").is_none());
    let source = include_str!("../src/preview_commands.rs");
    assert!(source.contains("sourcePathsEvent"));
    assert!(source.contains("preview_source_paths_script(&source_paths, refresh)"));
}

#[test]
fn preview_page_load_replays_empty_sources_after_manifest_becomes_unavailable() {
    let root = tempfile::tempdir().expect("adapter root");
    fs::create_dir(root.path().join("src")).expect("source directory");
    fs::write(root.path().join("src/First.vue"), "first").expect("first source");
    let mut adapter = PreviewAdapterState::new(root.path().to_path_buf());
    let initial = vec!["src/First.vue".to_owned()];
    assert!(!initial.is_empty());
    adapter.source_paths(&initial).expect("initial manifest");
    let missing = vec!["src/Missing.vue".to_owned()];
    assert!(!missing.is_empty());
    assert!(adapter.source_paths(&missing).is_err());
    adapter.advance_document().expect("navigation");
    adapter.advance_document().expect("page load start");
    let script = preview_source_paths_script(adapter.document_source_paths(), true)
        .expect("page load source event")
        .expect("page load sends source event");
    assert!(script.contains("detail:[]"));
    assert!(!script.contains("src/First.vue"));
    assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Unavailable);
    let source = include_str!("../src/preview_commands.rs");
    assert!(source.contains("preview_source_paths_script(state.document_source_paths(), true)"));
}

#[test]
fn preview_initial_manifest_failure_keeps_revision_root_for_refresh() {
    let root = tempfile::tempdir().expect("adapter root");
    fs::create_dir(root.path().join("src")).expect("source directory");
    let changed_paths = vec!["src/Later.vue".to_owned()];
    assert!(!changed_paths.is_empty());
    let (mut adapter, initial_paths) = PreviewAdapterState::with_initial_source_paths(
        Some(root.path().to_path_buf()),
        &changed_paths,
    );
    assert!(initial_paths.is_empty());
    assert!(adapter.document_source_paths().is_empty());
    assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Unavailable);

    fs::write(root.path().join("src/Later.vue"), "later").expect("source arrives");
    let (refreshed_paths, refresh) =
        adapter.source_paths(&changed_paths).expect("refreshed manifest");
    assert_eq!(refreshed_paths, changed_paths);
    assert!(refresh);
    assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Absent);
    let handshake = serde_json::json!({
        "sessionId": "preview-session",
        "revision": "a".repeat(PREVIEW_OID_BYTES),
        "documentEpoch": adapter.document_epoch(),
        "message": {"kind":"handshake", "value":{
            "protocolVersion":PREVIEW_ADAPTER_PROTOCOL_VERSION,
            "adapterName":"test-adapter", "adapterVersion":"1.0",
            "buildMode":"developmentClient", "capabilities":["sourceMapping"]
        }}
    })
    .to_string();
    adapter
        .accept_raw(&handshake, "preview-session", &"a".repeat(PREVIEW_OID_BYTES))
        .expect("recovered handshake");
    let mount = serde_json::json!({
        "sessionId": "preview-session",
        "revision": "a".repeat(PREVIEW_OID_BYTES),
        "documentEpoch": adapter.document_epoch(),
        "message": {"kind":"mounted", "value":{
            "instanceId":"later",
            "source":{"path":"src/Later.vue","line":1,"column":1,
                "evidence":"runtimeComponent"},
            "rootId":null
        }}
    })
    .to_string();
    adapter
        .accept_raw(&mount, "preview-session", &"a".repeat(PREVIEW_OID_BYTES))
        .expect("recovered mount");
    let snapshot = adapter.snapshot();
    assert_eq!(snapshot.status, PreviewAdapterStatus::Available);
    assert!(!snapshot.instances.is_empty());
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].source.path, "src/Later.vue");
    let source = include_str!("../src/preview_commands.rs");
    assert!(source.contains(
        "PreviewAdapterState::with_initial_source_paths(\n                            Some(source.root),\n                            &changed_paths,\n                        )"
    ));
}

#[test]
fn preview_manifest_refresh_acknowledges_old_mount_before_new_handshake() {
    let root = tempfile::tempdir().expect("adapter root");
    fs::create_dir(root.path().join("src")).expect("source directory");
    fs::write(root.path().join("src/First.vue"), "first").expect("first source");
    fs::write(root.path().join("src/Later.vue"), "later").expect("later source");
    let mut adapter = PreviewAdapterState::new(root.path().to_path_buf());
    let initial = vec!["src/First.vue".to_owned()];
    assert!(!initial.is_empty());
    adapter.source_paths(&initial).expect("initial manifest");
    let session_id = "preview-session";
    let revision = "a".repeat(PREVIEW_OID_BYTES);
    let navigation = |message: serde_json::Value| {
        let payload = serde_json::json!({
            "sessionId": session_id,
            "revision": revision,
            "documentEpoch": 0,
            "message": message,
        })
        .to_string();
        tauri::Url::parse_with_params(
            "gitvane-preview-adapter://message/",
            &[("payload", payload.as_str())],
        )
        .expect("adapter navigation")
    };
    let handshake = navigation(serde_json::json!({"kind":"handshake", "value":{
        "protocolVersion":PREVIEW_ADAPTER_PROTOCOL_VERSION,"adapterName":"test-adapter",
        "adapterVersion":"1.0","buildMode":"developmentClient",
        "capabilities":["sourceMapping"]
    }}));
    assert_eq!(
        receive_preview_adapter_navigation(&mut adapter, &handshake, session_id, &revision),
        Some(0)
    );
    let old_mount = navigation(serde_json::json!({"kind":"mounted", "value":{
        "instanceId":"old","source":{"path":"src/First.vue","line":1,"column":1,
        "evidence":"runtimeComponent"},"rootId":null
    }}));
    let refreshed = vec!["src/Later.vue".to_owned()];
    assert!(!refreshed.is_empty());
    adapter.source_paths(&refreshed).expect("refreshed manifest");
    assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Absent);
    assert_eq!(
        receive_preview_adapter_navigation(&mut adapter, &old_mount, session_id, &revision),
        Some(0)
    );
    assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Error);
    assert!(adapter.snapshot().instances.is_empty());
    assert_eq!(
        receive_preview_adapter_navigation(&mut adapter, &handshake, session_id, &revision),
        Some(0)
    );
    let new_mount = navigation(serde_json::json!({"kind":"mounted", "value":{
        "instanceId":"new","source":{"path":"src/Later.vue","line":1,"column":1,
        "evidence":"runtimeComponent"},"rootId":null
    }}));
    assert_eq!(
        receive_preview_adapter_navigation(&mut adapter, &new_mount, session_id, &revision),
        Some(0)
    );
    let snapshot = adapter.snapshot();
    assert_eq!(snapshot.status, PreviewAdapterStatus::Available);
    assert!(!snapshot.instances.is_empty());
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].source.path, "src/Later.vue");
}

#[test]
fn preview_webview_adapter_uses_running_guest_launch_source() {
    let source = include_str!("../src/preview_commands.rs");
    let opening =
        source.split("pub async fn open_preview_webview(").nth(1).expect("preview webview command");
    let opening = opening.split("#[tauri::command]").next().expect("preview webview body");
    assert!(opening.contains(".live_adapter_source(&key.identity, key.generation)"));
    assert!(opening.contains("PreviewAdapterState::for_revision("));
    assert!(opening.contains("source.revision_files.clone()"));
    assert!(opening.contains("&revision_files"));
    assert!(source.contains("\"revisionFiles\": revision_files"));
    assert!(!opening.contains("service.settings(key.identity.clone())"));
}

#[tokio::test]
async fn preview_reopened_child_survives_stale_installation_and_cleanup() {
    let key = PreviewSessionKey {
        identity: PreviewIdentity {
            repository_identity: "directory:1:2".into(),
            provider_repository_id: "provider:1".into(),
            pull_request_id: "pull:1".into(),
            revision: "a".repeat(40),
        },
        generation: 2,
    };
    let registry = Mutex::new(PreviewOpenRegistry::default());
    registry.lock().expect("registry").register(key.clone(), "first".into(), "first child");
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let installation = await_preview_installation(receiver, &registry, |state| {
        preview_installation_is_current(state, &key, "first")
    });
    tokio::pin!(installation);
    let mut context = Context::from_waker(Waker::noop());
    assert!(Future::poll(installation.as_mut(), &mut context).is_pending());
    {
        let mut state = registry.lock().expect("registry");
        assert_eq!(state.keys().count(), REGISTERED_CHILD_COUNT);
        assert_eq!(state.take_current(&key, None), Some(("first".into(), "first child")));
        state.register(key.clone(), "second".into(), "replacement child");
        assert_eq!(state.keys().count(), REGISTERED_CHILD_COUNT);
        assert!(!preview_installation_is_current(&state, &key, "first"));
    }
    sender.send(Ok(())).expect("installation completion");
    match installation.await {
        Ok(_) => panic!("stale installation was accepted"),
        Err(error) => assert_eq!(error.code, IpcErrorCode::Refused),
    }
    let mut registry = registry.lock().expect("registry");
    assert_eq!(registry.keys().count(), REGISTERED_CHILD_COUNT);
    assert_eq!(registry.take_current(&key, Some("first")), None);
    assert_eq!(registry.keys().count(), REGISTERED_CHILD_COUNT);
    assert!(registry.is_current(&key, "second"));
    assert_eq!(
        registry.take_current(&key, Some("second")),
        Some(("second".into(), "replacement child"))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn preview_media_capture_permission_callback_returns_deny() {
    use std::cell::Cell;
    use std::rc::Rc;

    use block2::RcBlock;
    use ngg::preview_commands::deny_preview_permission;
    use objc2_web_kit::WKPermissionDecision;

    let observed = Rc::new(Cell::new(None));
    let callback_observed = observed.clone();
    let decision_handler = RcBlock::new(move |decision: WKPermissionDecision| {
        callback_observed.set(Some(decision));
    });
    deny_preview_permission(&decision_handler);
    assert_eq!(observed.get(), Some(WKPermissionDecision::Deny));
    let source = include_str!("../src/preview_commands.rs");
    assert!(
        source.contains("requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:")
    );
    assert!(source.contains("view.setUIDelegate(Some(protocol));"));
    assert!(source.contains("OBJC_ASSOCIATION_RETAIN_NONATOMIC"));
}

#[cfg(target_os = "linux")]
#[test]
fn preview_linux_permission_signal_denies_and_handles_requests() {
    use std::cell::{Cell, RefCell};

    use ngg::preview_commands::{
        PreviewPermissionHandler, PreviewPermissionPlatform, register_preview_permission_handler,
    };

    struct Fixture {
        handler: RefCell<Option<PreviewPermissionHandler<Cell<bool>>>>,
    }

    impl PreviewPermissionPlatform for Fixture {
        type Request = Cell<bool>;

        fn connect(&self, handler: PreviewPermissionHandler<Self::Request>) {
            self.handler.replace(Some(handler));
        }

        fn deny(request: &Self::Request) {
            request.set(true);
        }
    }

    let fixture = Fixture { handler: RefCell::new(None) };
    register_preview_permission_handler(&fixture);
    let registered = fixture.handler.borrow();
    let handler = registered.as_ref().expect("permission handler registered");
    let denied = Cell::new(false);
    assert!(handler(&denied));
    assert!(denied.get());
}

#[test]
fn closing_preview_webview_invalidates_mapping_before_releasing_the_webview_lock() {
    let source = include_str!("../src/preview_commands.rs");
    let close = source.split("fn close_registered(").nth(1).expect("close helper");
    let close = close.split("fn close_other_revisions(").next().expect("close body");
    let invalidation = close.find("service.invalidate_adapter(").expect("mapping invalidation");
    let webview_close = close.find("entry.webview.close()").expect("webview close");
    assert!(invalidation < webview_close);
    let command =
        source.split("pub async fn close_preview_webview(").nth(1).expect("close command");
    let command = command.split("#[tauri::command]").next().expect("close command body");
    assert!(command.contains("close_registered(&mut state, &key, None, &service)"));
    let poll = source.split("pub async fn get_preview_adapter(").nth(1).expect("adapter poll");
    let poll = poll.split("#[tauri::command]").next().expect("adapter poll body");
    assert!(poll.contains("service.publish_adapter("));
    assert!(!poll.contains("drop(state)"));
}

fn glob_matches(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let mut matches = vec![vec![false; value.len() + 1]; pattern.len() + 1];
    matches[0][0] = true;
    for index in 1..=pattern.len() {
        if pattern[index - 1] == b'*' {
            matches[index][0] = matches[index - 1][0];
        }
        for column in 1..=value.len() {
            matches[index][column] = match pattern[index - 1] {
                b'*' => matches[index - 1][column] || matches[index][column - 1],
                b'?' => matches[index - 1][column - 1],
                byte => byte == value[column - 1] && matches[index - 1][column - 1],
            };
        }
    }
    matches[pattern.len()][value.len()]
}

fn preview_label_has_no_matching_window_or_webview_capability_glob() {
    let files = capability_files();
    assert!(files.len() >= CAPABILITY_FILE_COUNT);
    let preview_label = format!("{PREVIEW_WEBVIEW_LABEL_PREFIX}0123456789abcdef0123456789abcdef");
    let mut scopes = 0;
    for file in files {
        assert_eq!(file.extension().and_then(|extension| extension.to_str()), Some("json"));
        let capability: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).expect("capability contents"))
                .expect("capability JSON");
        for field in ["windows", "webviews"] {
            if let Some(patterns) = capability.get(field) {
                let patterns = patterns.as_array().expect("capability scope array");
                scopes += patterns.len();
                for pattern in patterns {
                    let pattern = pattern.as_str().expect("capability scope pattern");
                    assert!(
                        !glob_matches(pattern, &preview_label),
                        "{} matches {field}",
                        file.display()
                    );
                }
            }
        }
    }
    assert!(scopes >= CAPABILITY_FILE_COUNT);
}

fn preview_navigation_accepts_only_the_host_verified_loopback_origin() {
    let endpoint: tauri::Url = "http://127.0.0.1:45678/".parse().expect("endpoint");
    let check = |raw: &str, expected| {
        let requested: tauri::Url = raw.parse().expect("requested URL");
        assert_eq!(preview_navigation_allowed(&endpoint, &requested), expected, "{requested}");
    };
    check("http://127.0.0.1:45678/path", true);
    check("http://127.0.0.1:45679/path", false);
    check("http://localhost:45678/path", false);
    check("https://127.0.0.1:45678/path", false);
    check("http://127.0.0.2:45678/path", false);
    check("http://user@127.0.0.1:45678/path", false);
    check("http://127.0.0.1.evil.invalid:45678/path", false);
}

#[test]
fn preview_route_navigation_rejects_unsafe_paths() {
    let endpoint: tauri::Url = "http://127.0.0.1:45678/".parse().expect("endpoint");
    let valid = preview_route_url(&endpoint, "/component").expect("route");
    assert_eq!(valid.as_str(), "http://127.0.0.1:45678/component");
    assert!(preview_route_url(&endpoint, "//evil.invalid/").is_err());
    assert!(preview_route_url(&endpoint, "/../private").is_err());
    assert!(preview_route_url(&endpoint, "/route?token=secret").is_err());
}

fn preview_bounds_are_clamped_to_the_main_window() {
    let check = |bounds, expected| {
        let actual = clamp_preview_bounds(bounds, 200.0, 200.0)
            .map(|bounds| (bounds.x, bounds.y, bounds.width, bounds.height));
        assert_eq!(actual, expected);
    };
    check(
        PreviewBounds { x: -20.0, y: 10.0, width: 100.0, height: 90.0 },
        Some((0.0, 10.0, 80.0, 90.0)),
    );
    check(
        PreviewBounds { x: 180.0, y: 190.0, width: 100.0, height: 90.0 },
        Some((180.0, 190.0, 20.0, 10.0)),
    );
    check(PreviewBounds { x: 210.0, y: 10.0, width: 100.0, height: 90.0 }, None);
    check(PreviewBounds { x: f64::NAN, y: 10.0, width: 100.0, height: 90.0 }, None);
}

fn preview_session_key_refuses_stale_generation_and_missing_endpoint() {
    assert_eq!(
        preview_session_key("unknown").expect_err("unknown session").code,
        IpcErrorCode::Refused
    );
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".into(),
        provider_repository_id: "provider:1".into(),
        pull_request_id: "pull:1".into(),
        revision: "a".repeat(40),
    };
    let key = PreviewSessionKey { identity: identity.clone(), generation: 2 };
    let encoded = serde_json::to_string(&key).expect("session key");
    assert_eq!(preview_session_key(&encoded).expect("valid session key"), key);
    let session = PreviewSession {
        identity,
        generation: 2,
        phase: PreviewPhase::Running,
        connection: PreviewConnection::Connected,
        failure: None,
        stop_reason: None,
        cleanup_error: false,
        endpoint: Some("http://127.0.0.1:45678".into()),
        logs: Vec::new(),
        dropped_log_bytes: 0,
        guest_running: Some(true),
        snapshot_residue: Some(false),
    };
    assert!(preview_session_is_live(&key, &session));
    let stale = PreviewSessionKey { generation: 1, ..key.clone() };
    assert!(!preview_session_is_live(&stale, &session));
    let mut unavailable = session;
    unavailable.endpoint = None;
    assert!(!preview_session_is_live(&key, &unavailable));
}
#[test]
fn preview_adapter_navigation_channel_accepts_only_bounded_messages() {
    let source = include_str!("../src/preview_commands.rs");
    let callback = source
        .split_once(".on_navigation(move |url| {")
        .expect("adapter navigation callback")
        .1
        .split_once(".on_new_window")
        .expect("adapter navigation boundary")
        .0;
    assert!(callback.contains("receive_preview_adapter_navigation("));
    assert!(callback.contains("preview_navigation_allowed(&navigation_origin, &current)"));
    assert!(callback.contains("advance_document()"));
    assert!(source.contains(".on_page_load(move |webview, payload|"));
    assert!(source.contains("preview_adapter_epoch_script(state.document_epoch())"));
    let valid: tauri::Url =
        "gitvane-preview-adapter://message/?payload=%7B%22kind%22%3A%22handshake%22%7D"
            .parse()
            .expect("channel URL");
    assert_eq!(
        preview_adapter_navigation_payload(&valid).as_deref(),
        Some("{\"kind\":\"handshake\"}")
    );
    for raw in [
        "gitvane-preview-adapter://wrong/?payload=x",
        "gitvane-preview-adapter://message/other?payload=x",
        "gitvane-preview-adapter://message/?payload=x&other=y",
        "gitvane-preview-adapter://message/?payload=x#fragment",
        "gitvane-preview-adapter://user@message/?payload=x",
    ] {
        let url: tauri::Url = raw.parse().expect("rejected URL");
        assert_eq!(preview_adapter_navigation_payload(&url), None);
    }
    let oversized = format!(
        "gitvane-preview-adapter://message/?payload={}",
        "x".repeat(shared_types::preview::MAX_PREVIEW_ADAPTER_MESSAGE_BYTES + 1)
    );
    let url: tauri::Url = oversized.parse().expect("oversized URL");
    assert_eq!(preview_adapter_navigation_payload(&url), None);

    let root = tempfile::tempdir().expect("adapter root");
    fs::create_dir(root.path().join("src")).expect("source directory");
    fs::write(root.path().join("src/App.vue"), "component").expect("source file");
    let mut adapter = PreviewAdapterState::new(root.path().to_path_buf());
    let session_id = "preview-session";
    let revision = "a".repeat(PREVIEW_OID_BYTES);
    let message = |value: serde_json::Value| {
        serde_json::json!({"sessionId": session_id, "revision": revision, "documentEpoch": 0, "message": value})
            .to_string()
    };
    for rejected in [
        url,
        "gitvane-preview-adapter://message/?payload=%7B"
            .parse::<tauri::Url>()
            .expect("malformed channel payload"),
    ] {
        adapter
            .accept_raw(
                &message(serde_json::json!({"kind":"handshake", "value":{
                    "protocolVersion":PREVIEW_ADAPTER_PROTOCOL_VERSION,"adapterName":"test-adapter","adapterVersion":"1.0",
                    "buildMode":"developmentClient","capabilities":["sourceMapping","focus"]
                }})),
                session_id,
                &revision,
            )
            .expect("adapter handshake");
        adapter
            .accept_raw(
                &message(serde_json::json!({"kind":"mounted", "value":{
                    "instanceId":"first","source":{"path":"src/App.vue","line":3,"column":2,
                    "evidence":"compilerSourceMap"},"rootId":null
                }})),
                session_id,
                &revision,
            )
            .expect("mounted instance");
        assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Available);
        assert_eq!(adapter.snapshot().instances.len(), 1);
        receive_preview_adapter_navigation(&mut adapter, &rejected, session_id, &revision);
        assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Error);
        assert_eq!(adapter.snapshot().instances.len(), 0);
        assert!(adapter.can_focus("first").is_err());
    }

    let mut adapter = PreviewAdapterState::new(root.path().to_path_buf());
    let messages = [
        serde_json::json!({"kind":"handshake", "value":{
            "protocolVersion":PREVIEW_ADAPTER_PROTOCOL_VERSION,"adapterName":"test-adapter",
            "adapterVersion":"1.0","buildMode":"developmentClient",
            "capabilities":["sourceMapping","focus"]
        }}),
        serde_json::json!({"kind":"mounted", "value":{
            "instanceId":"first","source":{"path":"src/App.vue","line":3,"column":2,
            "evidence":"compilerSourceMap"},"rootId":null
        }}),
        serde_json::json!({"kind":"mounted", "value":{
            "instanceId":"second","source":{"path":"src/App.vue","line":3,"column":2,
            "evidence":"compilerSourceMap"},"rootId":null
        }}),
        serde_json::json!({"kind":"mounted", "value":{
            "instanceId":"third","source":{"path":"src/App.vue","line":3,"column":2,
            "evidence":"compilerSourceMap"},"rootId":null
        }}),
    ];
    assert!(!messages.is_empty());
    for value in messages {
        let wire = message(value);
        let navigation = tauri::Url::parse_with_params(
            "gitvane-preview-adapter://message/",
            &[("payload", wire.as_str())],
        )
        .expect("queued adapter navigation");
        assert_eq!(
            receive_preview_adapter_navigation(&mut adapter, &navigation, session_id, &revision),
            Some(0)
        );
    }
    let snapshot = adapter.snapshot();
    assert_eq!(snapshot.status, PreviewAdapterStatus::Available);
    assert_eq!(snapshot.instances.len(), 3);
    assert!(adapter.can_focus("third").is_ok());
    adapter.advance_document().expect("next document");
    let previous = message(serde_json::json!({"kind":"error"}));
    let stale_navigation = tauri::Url::parse_with_params(
        "gitvane-preview-adapter://message/",
        &[("payload", previous.as_str())],
    )
    .expect("previous document navigation");
    assert_eq!(
        receive_preview_adapter_navigation(&mut adapter, &stale_navigation, session_id, &revision),
        None
    );
    assert_eq!(adapter.snapshot().status, PreviewAdapterStatus::Absent);
}

#[test]
fn preview_adapter_epoch_bridge_targets_the_loaded_document() {
    let script = preview_adapter_epoch_script(7);
    assert!(script.contains("gitvane-preview-epoch"));
    assert!(script.contains("detail:7"));
    let acknowledgement = preview_adapter_ack_script(7);
    assert!(acknowledgement.contains("gitvane-preview-ack"));
    assert!(acknowledgement.contains("detail:7"));
    let source = include_str!("../src/preview_commands.rs");
    assert!(source.contains("PageLoadEvent::Started"));
    assert!(source.contains("PageLoadEvent::Finished"));
}

#[test]
fn preview_focus_command_serializes_instance_identity_as_data() {
    let instance_id = "mounted\";window.alert(1);//";
    let script = preview_focus_script(instance_id.to_owned()).expect("focus script");
    let (_, tail) = script.split_once("detail:").expect("typed command detail");
    let payload = tail.strip_suffix("}))").expect("focus event closure");
    let command: serde_json::Value = serde_json::from_str(payload).expect("focus command JSON");
    assert_eq!(command["kind"], "focus");
    assert_eq!(command["value"]["instanceId"], instance_id);
}

#[test]
fn reopened_panel_owns_webview_after_stale_attach_finishes() {
    const STALE_PANEL: u64 = 1;
    const REOPENED_PANEL: u64 = 2;
    let mut owner = PreviewWebviewOwner::new(STALE_PANEL);
    assert!(owner.claim(REOPENED_PANEL));
    assert!(!owner.owns(STALE_PANEL));
    assert!(!owner.claim(STALE_PANEL));
    assert!(owner.owns(REOPENED_PANEL));
}

#[test]
fn preview_cleanup_borrows_named_registry_guards() {
    let source = include_str!("../src/preview_commands.rs");
    let calls = source.matches("close_registered(&mut state,").count();
    assert!(calls > 0);
    assert!(!source.contains("&mut webviews.inner.lock()"));
}

#[cfg(target_os = "macos")]
#[test]
fn preview_delegate_initializes_ivars_and_handles_nil_init() {
    let source = include_str!("../src/preview_commands.rs");
    assert!(source.contains("Self::alloc(mtm).set_ivars(())"));
    assert!(source.contains("let initialized: Option<Retained<Self>>"));
    assert!(source.contains("initialized.ok_or_else(refused)"));
    assert!(source.contains("PreviewPermissionDelegate::new(mtm)?"));
}

#[test]
fn stale_registration_cleanup_preserves_reopened_panel_owner() {
    const SESSION_GENERATION: u64 = 2;
    const STALE_PANEL: u64 = 1;
    const REOPENED_PANEL: u64 = 2;
    const REVISION_LENGTH: usize = 40;
    let key = PreviewSessionKey {
        identity: PreviewIdentity {
            repository_identity: "directory:1:2".into(),
            provider_repository_id: "provider:1".into(),
            pull_request_id: "pull:1".into(),
            revision: "a".repeat(REVISION_LENGTH),
        },
        generation: SESSION_GENERATION,
    };
    let mut registry = PreviewOpenRegistry::default();
    registry.register(key.clone(), "first".into(), PreviewWebviewOwner::new(STALE_PANEL));
    assert_eq!(registry.keys().count(), REGISTERED_CHILD_COUNT);
    let (_, mut owner) = registry.take_current(&key, Some("first")).expect("first owner");
    assert!(owner.claim(REOPENED_PANEL));
    registry.register(key.clone(), "second".into(), owner);
    assert_eq!(registry.keys().count(), REGISTERED_CHILD_COUNT);
    assert!(registry.take_current(&key, Some("first")).is_none());
    let (_, current) = registry.take_current(&key, Some("second")).expect("reopened owner");
    assert!(current.owns(REOPENED_PANEL));
    assert!(!current.owns(STALE_PANEL));
}
