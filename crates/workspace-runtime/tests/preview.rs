use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use git2::{Repository, Signature};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::preview::{
    PREVIEW_OID_BYTES, PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewFailure,
    PreviewIdentity, PreviewIdentityOutcome, PreviewPhase, PreviewProposal, PreviewProposalLayer,
    PreviewReadiness, PreviewSession, PreviewSessionOutcome, PreviewStartAuthorization,
    PreviewStartOutcome, PreviewStopReason, PreviewUnavailable, StartPreviewRequest,
};
use shared_types::preview::{PreviewAdapterCapability, PreviewAdapterStatus};
use shared_types::repository_configuration::ConfigurationScope;
use store::open_app_sql_store;
use workspace_runtime::preview::{
    PREVIEW_IDLE_TIMEOUT, PREVIEW_LOG_CAPACITY_BYTES, PreviewClock, PreviewGuest,
    PreviewGuestLauncher, PreviewGuestLimits, PreviewGuestStop, PreviewLaunchRequest,
    PreviewService, prepare_preview_workspace, prepare_preview_workspace_recorded,
};
use workspace_runtime::preview_adapter::PreviewAdapterState;

const ADAPTER_SESSION_ID: &str = "preview-session";
const ADAPTER_REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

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
fn react_source_manifest_accepts_only_files_inside_the_live_revision() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let accepted = vec!["src/App.vue".to_owned(), "src/App.vue".to_owned()];
    let (accepted_paths, refresh) = state.source_paths(&accepted).expect("revision paths");
    assert!(!accepted_paths.is_empty());
    assert_eq!(accepted_paths, vec!["src/App.vue"]);
    assert!(refresh);
    let rejected = ["../secret", "/etc/passwd", "src/../App.vue"];
    let mut rejected_count = 0;
    for path in rejected {
        if state.source_paths(&[path.to_owned()]).is_err() {
            rejected_count += 1;
        }
    }
    assert!(rejected_count > 0);
    assert_eq!(rejected_count, rejected.len());
    std::os::unix::fs::symlink("/etc/passwd", root.path().join("src/escape.tsx"))
        .expect("outside symlink");
    assert!(state.source_paths(&["src/escape.tsx".to_owned()]).is_err());
    std::fs::remove_dir_all(root.path().join("src")).expect("remove revision sources");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    let deleted = vec!["src/App.vue".to_owned()];
    assert!(matches!(
        state.source_paths(&deleted),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
}

#[test]
fn react_source_manifest_refreshes_after_pagination_and_recovers_from_missing_paths() {
    let root = adapter_root();
    std::fs::write(root.path().join("src/Later.vue"), "later").expect("later source file");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let first = vec!["src/App.vue".to_owned()];
    let (initial, refresh) = state.source_paths(&first).expect("initial manifest");
    assert!(!initial.is_empty());
    assert_eq!(initial, first);
    assert!(refresh);
    let handshake = adapter_handshake(&["sourceMapping"]);
    state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("initial handshake");
    state
        .accept_raw(
            &adapter_wire(serde_json::json!({"kind":"mounted","value":adapter_instance("first", "src/App.vue")})),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("initial mount");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Available);

    let paginated = vec!["src/App.vue".to_owned(), "src/Later.vue".to_owned()];
    let (refreshed, refresh) = state.source_paths(&paginated).expect("paginated manifest");
    assert!(!refreshed.is_empty());
    assert_eq!(refreshed, paginated);
    assert!(refresh);
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    state
        .accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("refreshed handshake");
    state
        .accept_raw(
            &adapter_wire(serde_json::json!({"kind":"mounted","value":adapter_instance("later", "src/Later.vue")})),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("paginated mount");
    let snapshot = state.snapshot();
    assert!(!snapshot.instances.is_empty());
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].source.path, "src/Later.vue");

    let missing = vec!["src/Missing.vue".to_owned()];
    assert!(matches!(
        state.source_paths(&missing),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
    std::fs::write(root.path().join("src/Missing.vue"), "recovered")
        .expect("recovered source file");
    let (recovered, refresh) = state.source_paths(&missing).expect("recovered manifest");
    assert!(!recovered.is_empty());
    assert_eq!(recovered, missing);
    assert!(refresh);
    state
        .accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("recovered handshake");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Available);
}

#[test]
fn react_source_manifest_duplicate_preserves_mounted_sources() {
    let root = adapter_root();
    std::fs::write(root.path().join("src/Later.vue"), "later").expect("later source file");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let paths = vec!["src/App.vue".to_owned(), "src/Later.vue".to_owned()];
    assert!(!paths.is_empty());
    let (_, initial_refresh) = state.source_paths(&paths).expect("initial manifest");
    assert!(initial_refresh);
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("initial handshake");
    state
        .accept_raw(
            &adapter_wire(serde_json::json!({"kind":"mounted","value":adapter_instance("first", "src/App.vue")})),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("initial mount");
    let (duplicate, refresh) = state.source_paths(&paths).expect("duplicate manifest");
    assert_eq!(duplicate, paths);
    assert!(!refresh);
    let reordered = paths.iter().rev().cloned().collect::<Vec<_>>();
    assert_ne!(reordered, paths);
    let (reordered_paths, reordered_refresh) =
        state.source_paths(&reordered).expect("reordered manifest");
    assert!(!reordered_paths.is_empty());
    assert_eq!(reordered_paths, reordered);
    assert!(!reordered_refresh);
    let snapshot = state.snapshot();
    assert_eq!(snapshot.status, PreviewAdapterStatus::Available);
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].source.path, "src/App.vue");
    assert!(state.can_focus("first").is_ok());
}

#[test]
fn react_source_manifest_restores_previous_paths_after_unavailable_update() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let paths = vec!["src/App.vue".to_owned()];
    assert!(!paths.is_empty());
    state.source_paths(&paths).expect("initial manifest");
    let handshake = adapter_handshake(&["sourceMapping"]);
    state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("initial handshake");
    let missing = vec!["src/Missing.vue".to_owned()];
    assert!(!missing.is_empty());
    assert!(matches!(
        state.source_paths(&missing),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    let (restored, refresh) = state.source_paths(&paths).expect("previous manifest restored");
    assert_eq!(restored, paths);
    assert!(refresh);
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("restored handshake");
    state
        .accept_raw(
            &adapter_wire(serde_json::json!({"kind":"mounted","value":adapter_instance("restored", "src/App.vue")})),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("restored mount");
    let snapshot = state.snapshot();
    assert_eq!(snapshot.status, PreviewAdapterStatus::Available);
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].source.path, "src/App.vue");
}

#[test]
fn react_source_manifest_remains_unavailable_after_navigation_until_revalidated() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let initial = vec!["src/App.vue".to_owned()];
    assert!(!initial.is_empty());
    state.source_paths(&initial).expect("initial manifest");
    assert_eq!(state.document_source_paths(), initial);
    let missing = vec!["src/Missing.vue".to_owned()];
    assert!(!missing.is_empty());
    assert!(matches!(
        state.source_paths(&missing),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert!(state.document_source_paths().is_empty());
    assert_eq!(state.advance_document().expect("navigation epoch"), 1);
    assert_eq!(state.advance_document().expect("page load epoch"), 2);
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    let handshake = adapter_wire_epoch(
        serde_json::json!({"kind":"handshake","value":{
            "protocolVersion":1,"adapterName":"test-adapter","adapterVersion":"1.0",
            "buildMode":"developmentClient","capabilities":["sourceMapping"]
        }}),
        state.document_epoch(),
    );
    let mounted = adapter_wire_epoch(
        serde_json::json!({"kind":"mounted","value":adapter_instance("stale", "src/App.vue")}),
        state.document_epoch(),
    );
    let messages = [&handshake, &mounted];
    assert!(!messages.is_empty());
    for message in messages {
        assert!(matches!(
            state.accept_raw(message, ADAPTER_SESSION_ID, ADAPTER_REVISION),
            Err(Error::PreviewSourceUnavailable {
                reason: PreviewSourceUnavailableReason::NotFound,
                ..
            })
        ));
    }
    let detached = tempfile::tempdir().expect("detached root parent");
    let detached_root = detached.path().join("revision");
    std::fs::rename(root.path(), &detached_root).expect("detach revision root");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    std::fs::rename(&detached_root, root.path()).expect("restore revision root");
    assert!(matches!(
        state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    state.invalidate();
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
    assert!(state.document_source_paths().is_empty());
    std::fs::write(root.path().join("src/Missing.vue"), "recovered")
        .expect("recovered source file");
    let (revalidated, refresh) = state.source_paths(&missing).expect("revalidated manifest");
    assert_eq!(revalidated, missing);
    assert!(refresh);
    assert_eq!(state.document_source_paths(), missing);
    state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("new handshake");
    let recovered_mount = adapter_wire_epoch(
        serde_json::json!({"kind":"mounted","value":adapter_instance("new", "src/Missing.vue")}),
        state.document_epoch(),
    );
    state.accept_raw(&recovered_mount, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("new mount");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Available);
    assert_eq!(state.snapshot().instances.len(), 1);
    assert_eq!(state.snapshot().instances[0].source.path, "src/Missing.vue");
}

#[test]
fn react_fixture_mapping_rejects_cross_revision_and_traversal_messages() {
    let root = tempfile::tempdir().expect("react snapshot");
    std::fs::create_dir(root.path().join("src")).expect("source directory");
    let fixture = include_str!(
        "../../../src/components/organisms/__tests__/fixtures/preview/react-vite/src/Counter.jsx"
    );
    assert!(!fixture.is_empty());
    std::fs::write(root.path().join("src/Counter.jsx"), fixture).expect("source file");
    std::fs::write(root.path().join("src/Hidden.jsx"), fixture).expect("other source file");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let paths = vec!["src/Counter.jsx".to_owned()];
    let (source_manifest, refresh) = state.source_paths(&paths).expect("source manifest");
    assert!(!source_manifest.is_empty());
    assert_eq!(source_manifest, paths);
    assert!(refresh);
    let handshake = adapter_wire(serde_json::json!({"kind":"handshake", "value":{
        "protocolVersion":1,"adapterName":"react","adapterVersion":"18.3.1",
        "buildMode":"developmentClient","capabilities":["sourceMapping","focus","multipleRoots"]
    }}));
    state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("handshake");
    let mounted = adapter_wire(serde_json::json!({"kind":"mounted", "value":{
        "instanceId":"react:1","source":{"path":"src/Counter.jsx","line":5,"column":10,
            "evidence":"runtimeComponent"},"rootId":"root:1"
    }}));
    let malicious = [
        adapter_wire(serde_json::json!({"kind":"mounted", "value":{
            "instanceId":"react:2","source":{"path":"../secret","line":1,"column":1,
                "evidence":"runtimeComponent"},"rootId":"root:1"
        }})),
        adapter_wire(serde_json::json!({"kind":"mounted", "value":{
            "instanceId":"react:2","source":{"path":"src/Hidden.jsx","line":1,"column":1,
                "evidence":"runtimeComponent"},"rootId":"root:1"
        }})),
        adapter_wire(serde_json::json!({"kind":"mounted", "value":{
            "instanceId":"react:2","source":{"path":"src/Counter.jsx","line":1,"column":1,
                "evidence":"runtimeComponent"},"rootId":"root:1"
        }}))
        .replace(ADAPTER_REVISION, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
    ];
    let mut rejected_count = 0;
    for raw in &malicious {
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("mounted");
        assert_eq!(state.snapshot().instances.len(), 1);
        assert!(state.can_focus("react:1").is_ok());
        if state.accept_raw(raw, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err() {
            rejected_count += 1;
        }
        assert_eq!(state.snapshot().status, PreviewAdapterStatus::Error);
        assert!(state.snapshot().instances.is_empty());
        state.accept_raw(&handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("restore");
    }
    assert!(rejected_count > 0);
    assert_eq!(rejected_count, malicious.len());
}

#[test]
fn preview_adapter_negotiates_capabilities_and_reports_unsupported_builds() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["routes"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake without mapping");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unsupported);
    let mounted = adapter_wire(
        serde_json::json!({"kind":"mounted", "value":adapter_instance("first", "src/App.vue")}),
    );
    assert!(state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("supported handshake");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Available);
    assert!(state.snapshot().capabilities.len() >= 2);
    assert!(state.snapshot().capabilities.contains(&PreviewAdapterCapability::Focus));
    let production = adapter_wire(serde_json::json!({"kind":"handshake", "value":{
        "protocolVersion":1,"adapterName":"test-adapter","adapterVersion":"1.0",
        "buildMode":"productionNoMetadata","capabilities":["sourceMapping"]}}));
    state
        .accept_raw(&production, ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("production handshake");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unsupported);
    let future = adapter_wire(serde_json::json!({"kind":"handshake", "value":{
        "protocolVersion":2,"adapterName":"test-adapter","adapterVersion":"2.0",
        "buildMode":"developmentClient","capabilities":["sourceMapping"]}}));
    state.accept_raw(&future, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("future handshake");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unsupported);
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
    assert_eq!(state.snapshot().instances.len(), 2);
    assert!(state.can_focus("first").is_ok());
    let unmounted =
        adapter_wire(serde_json::json!({"kind":"unmounted", "value":{"instanceId":"first"}}));
    state.accept_raw(&unmounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("unmount");
    assert_eq!(state.snapshot().instances.len(), 1);
    assert!(state.can_focus("first").is_err());
    let reused = adapter_wire(
        serde_json::json!({"kind":"reused", "value":adapter_instance("second", "src/App.vue")}),
    );
    state.accept_raw(&reused, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("reuse");
    assert_eq!(state.snapshot().instances.len(), 1);
    state.reset();
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    assert_eq!(state.snapshot().instances.len(), 0);
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("new handshake");
    assert!(state.accept_raw(&reused, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());

    let mut unavailable_state = PreviewAdapterState::unavailable();
    assert_eq!(unavailable_state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(unavailable_state.can_focus("first").is_err());
    let missing = root.path().join("missing-snapshot");
    let mut missing_state = PreviewAdapterState::new(missing);
    assert_eq!(missing_state.snapshot().status, PreviewAdapterStatus::Unavailable);
    let mut file_state = PreviewAdapterState::new(root.path().join("src/App.vue"));
    assert_eq!(file_state.snapshot().status, PreviewAdapterStatus::Unavailable);

    let paths = vec!["src/App.vue".to_owned()];
    assert!(!paths.is_empty());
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
    assert_eq!(state.snapshot().instances.len(), 1);
    let moved = tempfile::tempdir().expect("moved snapshot parent");
    std::fs::rename(root.path(), moved.path().join("original")).expect("move snapshot root away");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.document_source_paths().is_empty());
    assert_eq!(state.snapshot().instances.len(), 0);
    assert!(state.can_focus("first").is_err());
    assert!(matches!(
        state.accept_raw(&reused, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::RepositoryPathUnavailable { .. })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    std::fs::rename(moved.path().join("original"), root.path())
        .expect("restore original snapshot root");
    assert!(matches!(
        state.accept_raw(
            &adapter_handshake(&["sourceMapping"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION
        ),
        Err(Error::RepositoryPathUnavailable { .. })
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
        Err(Error::RepositoryPathUnavailable { .. })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
}

#[test]
fn preview_adapter_rejects_stale_cross_session_malformed_and_oversized_messages() {
    let root = adapter_root();
    let handshake = adapter_handshake(&["sourceMapping"]);
    for wrong in [
        handshake.replace(ADAPTER_SESSION_ID, "other-session"),
        handshake.replace(ADAPTER_REVISION, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        "{".to_owned(),
        "x".repeat(shared_types::preview::MAX_PREVIEW_ADAPTER_MESSAGE_BYTES + 1),
        adapter_wire(serde_json::json!({"kind":"futureMessage"})),
        adapter_wire(serde_json::json!({"kind":"error","unexpected":true})),
    ] {
        let mut state = PreviewAdapterState::new(root.path().to_path_buf());
        assert!(state.accept_raw(&wrong, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
        assert_eq!(state.snapshot().status, PreviewAdapterStatus::Error);
    }
}

#[test]
fn preview_adapter_rejects_traversal_unknown_sources_and_unnegotiated_roots() {
    let root = adapter_root();
    let unsafe_paths = ["../src/App.vue", "/tmp/App.vue", "src/../App.vue"];
    assert!(!unsafe_paths.is_empty());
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
        assert_eq!(state.snapshot().status, PreviewAdapterStatus::Error);
    }
    let mut missing_state = PreviewAdapterState::new(root.path().to_path_buf());
    missing_state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake before missing source");
    let missing_mount = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("missing", "src/Missing.vue")
    }));
    assert!(matches!(
        missing_state.accept_raw(&missing_mount, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert_eq!(missing_state.snapshot().status, PreviewAdapterStatus::Unavailable);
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
fn preview_adapter_missing_nested_source_directory_reports_not_found() {
    let root = adapter_root();
    let missing = root.path().join("src/missing/App.vue");
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("missing", "src/missing/App.vue")
    }));
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            path,
            reason: PreviewSourceUnavailableReason::NotFound
        }) if path == missing
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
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
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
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
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
}

#[test]
fn preview_adapter_inaccessible_nested_source_directory_reports_permission_denied() {
    let root = adapter_root();
    let inaccessible = root.path().join("src/inaccessible");
    std::fs::create_dir(&inaccessible).expect("inaccessible directory");
    std::fs::write(inaccessible.join("App.vue"), "component").expect("nested source");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("inaccessible", "src/inaccessible/App.vue")
    }));
    let mut mounted_state = PreviewAdapterState::new(root.path().to_path_buf());
    mounted_state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "focus"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("mounted source handshake");
    mounted_state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("mount");
    std::fs::set_permissions(&inaccessible, std::fs::Permissions::from_mode(0o000))
        .expect("deny source traversal");
    if inaccessible.join("App.vue").canonicalize().is_ok() {
        assert_eq!(unsafe { libc::geteuid() }, 0);
        std::fs::set_permissions(&inaccessible, std::fs::Permissions::from_mode(0o700))
            .expect("restore source directory");
        return;
    }
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "routes"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("handshake");
    assert!(matches!(
        mounted_state.can_focus("inaccessible"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::PermissionDenied,
            ..
        })
    ));
    assert_eq!(mounted_state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::PermissionDenied,
            ..
        })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(matches!(
        state.can_focus("inaccessible"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::PermissionDenied,
            ..
        })
    ));
    std::fs::set_permissions(&inaccessible, std::fs::Permissions::from_mode(0o700))
        .expect("restore source directory");
}

#[test]
fn preview_adapter_routes_are_hints_and_require_negotiation() {
    let root = adapter_root();
    let routes = adapter_wire(serde_json::json!({"kind":"routes", "value":{"candidates":[
        {"route":"/account", "source":null}
    ]}}));
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    assert!(state.accept_raw(&routes, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "routes"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("route handshake");
    state.accept_raw(&routes, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("route hints");
    assert_eq!(state.snapshot().route_candidates.len(), 1);
    let unsafe_route = adapter_wire(serde_json::json!({"kind":"routes", "value":{"candidates":[
        {"route":"//outside", "source":null}
    ]}}));
    assert!(state.accept_raw(&unsafe_route, ADAPTER_SESSION_ID, ADAPTER_REVISION).is_err());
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
        .expect("first document handshake");
    let previous = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("previous", "src/App.vue")
    }));
    state.accept_raw(&previous, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("previous mount");
    assert_eq!(state.snapshot().instances.len(), 1);
    assert_eq!(state.advance_document().expect("navigation epoch"), 1);
    state.accept_raw(&previous, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("stale mount dropped");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    assert!(state.snapshot().instances.is_empty());
    let old_error = adapter_wire(serde_json::json!({"kind":"error"}));
    state
        .accept_raw(&old_error, ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("stale error dropped");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    let current_handshake = adapter_wire_epoch(
        serde_json::json!({"kind":"handshake", "value":{
            "protocolVersion":1,"adapterName":"test-adapter","adapterVersion":"1.0",
            "buildMode":"developmentClient","capabilities":["sourceMapping","focus"]
        }}),
        state.document_epoch(),
    );
    state
        .accept_raw(&current_handshake, ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("current document handshake");
    let current_mount = adapter_wire_epoch(
        serde_json::json!({
            "kind":"mounted", "value":adapter_instance("current", "src/App.vue")
        }),
        state.document_epoch(),
    );
    state
        .accept_raw(&current_mount, ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("current document mount");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Available);
    assert_eq!(state.snapshot().instances.len(), 1);
    assert!(state.can_focus("current").is_ok());
}

#[test]
fn preview_adapter_removed_source_becomes_unavailable_on_read_and_focus() {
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
    assert_eq!(state.snapshot().instances.len(), 1);
    std::fs::remove_file(root.path().join("src/App.vue")).expect("remove source");
    assert!(matches!(
        state.can_focus("first"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.document_source_paths().is_empty());
    assert!(state.snapshot().instances.is_empty());
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
}

#[test]
fn preview_adapter_missing_manifest_source_clears_document_sources_on_mount() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    let paths = vec!["src/App.vue".to_owned()];
    assert!(!paths.is_empty());
    state.source_paths(&paths).expect("source manifest");
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake");
    std::fs::remove_file(root.path().join("src/App.vue")).expect("remove source");
    let mounted = adapter_wire(serde_json::json!({
        "kind":"mounted", "value":adapter_instance("first", "src/App.vue")
    }));
    assert!(matches!(
        state.accept_raw(&mounted, ADAPTER_SESSION_ID, ADAPTER_REVISION),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.document_source_paths().is_empty());
}

#[test]
fn preview_adapter_missing_unmounted_manifest_source_becomes_unavailable_on_poll() {
    let root = adapter_root();
    let source = root.path().join("src/App.vue");
    let paths = vec!["src/App.vue".to_owned()];
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state.source_paths(&paths).expect("source manifest");
    assert!(!state.document_source_paths().is_empty());
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    std::fs::remove_file(&source).expect("remove unmounted source");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.document_source_paths().is_empty());
    assert!(matches!(
        state.can_focus("unmounted"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));

    std::fs::write(&source, "restored component").expect("restore source");
    state.source_paths(&paths).expect("restored manifest");
    assert!(!state.document_source_paths().is_empty());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake without mount");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Available);
    std::fs::remove_file(&source).expect("remove unmounted source after handshake");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.document_source_paths().is_empty());
}

#[test]
fn preview_adapter_replaced_unmounted_manifest_source_refreshes_identity() {
    let root = adapter_root();
    let source = root.path().join("src/App.vue");
    let paths = vec!["src/App.vue".to_owned()];
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state.source_paths(&paths).expect("source manifest");
    assert!(!state.document_source_paths().is_empty());
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("handshake without mount");
    let replacement = root.path().join("src/Replacement.vue");
    std::fs::write(&replacement, "replacement component").expect("replacement contents");
    std::fs::rename(&replacement, &source).expect("replace unmounted source");
    let (_, refresh) = state.source_paths(&paths).expect("replacement manifest");
    assert!(refresh);
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
    state
        .accept_raw(&adapter_handshake(&["sourceMapping"]), ADAPTER_SESSION_ID, ADAPTER_REVISION)
        .expect("replacement handshake without mount");
    std::fs::write(&replacement, "next component").expect("next replacement contents");
    std::fs::rename(&replacement, &source).expect("replace unmounted source again");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.document_source_paths().is_empty());
    let (_, recovery_refresh) = state.source_paths(&paths).expect("revalidated manifest");
    assert!(recovery_refresh);
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Absent);
}

#[test]
fn preview_adapter_replaced_source_becomes_unavailable_on_read_and_focus() {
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
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.snapshot().instances.is_empty());
    assert!(matches!(
        state.can_focus("first"),
        Err(shared_errors::Error::RepositoryPathUnavailable { .. })
    ));
}

#[test]
fn preview_adapter_mounted_source_replaced_by_directory_reports_unavailable() {
    let root = adapter_root();
    let source = root.path().join("src/App.vue");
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
    assert_eq!(state.snapshot().instances.len(), 1);
    std::fs::remove_file(&source).expect("remove source file");
    std::fs::create_dir(&source).expect("replace source with directory");
    let resolved_source = source.canonicalize().expect("resolved source directory");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.snapshot().instances.is_empty());
    assert!(matches!(
        state.can_focus("first"),
        Err(Error::PreviewSourceUnavailable {
            path,
            reason: PreviewSourceUnavailableReason::Other
        }) if path == resolved_source
    ));
}

#[test]
fn preview_adapter_route_source_becomes_unavailable_after_removal() {
    let root = adapter_root();
    let mut state = PreviewAdapterState::new(root.path().to_path_buf());
    state
        .accept_raw(
            &adapter_handshake(&["sourceMapping", "routes"]),
            ADAPTER_SESSION_ID,
            ADAPTER_REVISION,
        )
        .expect("handshake");
    let routes = adapter_wire(serde_json::json!({"kind":"routes", "value":{"candidates":[
        {"route":"/component", "source":{"path":"src/App.vue","line":3,"column":2,
            "evidence":"compilerSourceMap"}}
    ]}}));
    state.accept_raw(&routes, ADAPTER_SESSION_ID, ADAPTER_REVISION).expect("route source");
    assert_eq!(state.snapshot().route_candidates.len(), 1);
    std::fs::remove_file(root.path().join("src/App.vue")).expect("remove route source");
    assert_eq!(state.snapshot().status, PreviewAdapterStatus::Unavailable);
    assert!(state.snapshot().route_candidates.is_empty());
}

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_CONTENT: &str = "first revision\n";
const SECOND_CONTENT: &str = "active revision\n";
const REGISTRATION_REFUSED: &str = "registration refused";
const MONITOR_TEST_DEADLINE: Duration = Duration::from_secs(3);
const LOG_OVERFLOW_BYTES: usize = 17;
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const SCRATCH_DIRECTORY_MODE: u32 = 0o700;
const STOP_QUEUED_OUTPUT: &[u8] = b"queued preview output";
const STOP_FINAL_OUTPUT: &[u8] = b"final preview output";

fn commit(repository: &Repository, root: &Path, content: &str) -> git2::Oid {
    let file = root.join("web/index.html");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("web directory");
    std::fs::write(&file, content).expect("worktree content");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("web/index.html")).expect("stage");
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
    store.put_preview_layers(identity, layers, proposal)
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
fn preview_snapshot_is_registered_before_revision_bytes_are_written() {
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
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: configured.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("session");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let snapshot = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &configured,
        |path| {
            assert!(path.is_dir());
            assert!(!path.join("web").exists());
            store.record_preview_snapshot(
                identity.clone(),
                session.generation,
                path.to_str().expect("snapshot path").to_owned(),
            )
        },
    )
    .expect("snapshot");
    let registered = store.list_preview_recovery_snapshots().expect("registered snapshots");
    assert_eq!(registered.len(), 1);
    assert_eq!(Path::new(&registered[0].path), snapshot.path());
    assert_eq!(
        std::fs::read_to_string(snapshot.path().join("web/index.html")).expect("snapshot content"),
        FIRST_CONTENT
    );
    std::mem::forget(snapshot);
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(identity).expect("recovered session"),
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

#[test]
fn failed_snapshot_extraction_clears_registered_ownership() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(
        &repository,
        directory.path(),
        "version https://git-lfs.github.com/spec/v1\noid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize 5\n",
    );
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: configured.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let service = PreviewService::new(Arc::clone(&store));
    let session = store.begin_preview_session(identity.clone()).expect("session");
    service.register_preparing_for_test(&session).expect("register preparation");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let result = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &configured,
        |path| {
            store.record_preview_snapshot(
                identity.clone(),
                session.generation,
                path.to_str().expect("snapshot path").to_owned(),
            )
        },
    );
    assert!(result.is_err());
    let pending = store.list_preview_recovery_snapshots().expect("pending snapshot");
    assert_eq!(pending.len(), 1);
    assert!(!Path::new(&pending[0].path).exists());
    service.fail_preparing_for_test(&session, false).expect("settle failed preparation");
    assert_eq!(store.list_preview_recovery_snapshots().expect("settled snapshot").len(), 0);
    let failed = store.get_preview_session(identity).expect("load session").expect("session");
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.failure, Some(shared_types::preview::PreviewFailure::Workspace));
    assert!(!failed.cleanup_error);
}

#[test]
fn refused_snapshot_registration_leaves_no_extracted_directory() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    let mut attempted_path = None;
    let refused = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal(),
        |path| {
            attempted_path = Some(path.to_path_buf());
            assert!(!path.join("web").exists());
            Err(shared_errors::Error::Validation { reason: REGISTRATION_REFUSED.to_owned() })
        },
    );
    assert!(
        matches!(refused, Err(shared_errors::Error::Validation { reason }) if reason == REGISTRATION_REFUSED)
    );
    assert!(!attempted_path.expect("attempted snapshot path").exists());
}

#[test]
fn preview_workspace_rejects_missing_project_root_and_cleans_up() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let mut proposal = proposal();
    proposal.project_root = "missing".to_owned();
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal
        )
        .is_err()
    );
    assert_eq!(repository.head().expect("head").target(), Some(reviewed));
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
fn preview_snapshot_rejects_gitlink_submodule() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let original = commit(&repository, directory.path(), FIRST_CONTENT);
    let mut web = repository.treebuilder(None).expect("web builder");
    web.insert("dependency", original, 0o160000).expect("gitlink");
    let web_id = web.write().expect("web tree");
    let mut root = repository.treebuilder(None).expect("root builder");
    root.insert("web", web_id, 0o040000).expect("web directory");
    let tree = repository.find_tree(root.write().expect("root tree")).expect("tree");
    let parent = repository.find_commit(original).expect("parent");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let revision = repository
        .commit(Some("HEAD"), &signature, &signature, "gitlink", &tree, &[&parent])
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
fn stop_during_preparation_cancels_and_removes_the_snapshot() {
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
    let service = PreviewService::new(Arc::clone(&store));
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    service.register_preparing_for_test(&session).expect("register preparation");
    let stopped = service.stop(identity.clone(), session.generation).expect("stop");
    assert!(
        matches!(stopped, PreviewSessionOutcome::Session(ref current) if current.phase == PreviewPhase::Stopping)
    );
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal,
    )
    .expect("workspace");
    let workspace_path = workspace.path().to_path_buf();
    service.finish_preparing_for_test(session, workspace).expect("cancelled cleanup");
    assert!(!workspace_path.exists());
    let final_session = store.get_preview_session(identity).expect("load").expect("session");
    assert_eq!(final_session.phase, PreviewPhase::Stopped);
    assert_eq!(final_session.stop_reason, Some(PreviewStopReason::Cancelled));
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn missing_recovery_repository_is_a_typed_unavailable_session() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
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
    store
        .record_preview_workspace(
            identity.clone(),
            session.generation,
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
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(identity.clone()).expect("outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    assert_eq!(
        store.get_preview_session(identity).expect("load").expect("session").phase,
        PreviewPhase::Preparing
    );
}

#[tokio::test]
async fn missing_recovery_repository_does_not_block_other_preview_sessions_or_starts() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let missing_identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "11111111111111111111111111111111".to_owned(),
        revision: revision.to_string(),
    };
    let healthy_identity = PreviewIdentity {
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        ..missing_identity.clone()
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let missing_session = begin_authorized_session(&store, missing_identity.clone());
    let healthy_session = begin_authorized_session(&store, healthy_identity.clone());
    let missing_name = "check-0123456789abcdef0123456789abcdef";
    let missing_path =
        std::env::temp_dir().join(git_engine::LOCAL_CHECK_WORKTREE_ROOT_PREFIX).join(missing_name);
    store
        .record_preview_workspace(
            missing_identity.clone(),
            missing_session.generation,
            data.path().join("removed-repository").to_str().expect("missing path").to_owned(),
            missing_name.to_owned(),
            missing_path.to_str().expect("managed path").to_owned(),
        )
        .expect("record missing workspace");
    let workspace = git_engine::create_local_check_worktree(
        directory.path().to_str().expect("repository path"),
        &revision.to_string(),
    )
    .expect("workspace");
    let healthy_path = workspace.path().to_path_buf();
    store
        .record_preview_workspace(
            healthy_identity.clone(),
            healthy_session.generation,
            workspace.common_repository_path().to_str().expect("common path").to_owned(),
            workspace.name().to_owned(),
            healthy_path.to_str().expect("workspace path").to_owned(),
        )
        .expect("record healthy workspace");
    std::mem::forget(workspace);
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);

    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(missing_identity.clone()).expect("missing outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    assert_eq!(
        service.session(healthy_identity.clone()).expect("healthy outcome"),
        PreviewSessionOutcome::Session(PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            guest_running: Some(false),
            snapshot_residue: Some(false),
            ..healthy_session
        })
    );
    assert!(!healthy_path.exists());
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
    let pending = store.list_preview_recovery_workspaces().expect("pending recovery");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].identity, missing_identity);
    assert_eq!(
        service
            .start(StartPreviewRequest {
                repository_path: directory.path().to_str().expect("repository path").to_owned(),
                identity: missing_identity.clone(),
            })
            .await
            .expect("missing start outcome"),
        PreviewStartOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    assert_eq!(
        service
            .start(StartPreviewRequest {
                repository_path: directory.path().to_str().expect("repository path").to_owned(),
                identity: healthy_identity,
            })
            .await
            .expect("start outcome"),
        PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository)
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

#[test]
fn missing_snapshot_on_restart_is_cleanly_recovered() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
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
        .expect("authorization");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    store
        .record_preview_snapshot(
            identity.clone(),
            session.generation,
            std::env::temp_dir()
                .canonicalize()
                .expect("temporary root")
                .join(git_engine::PREVIEW_SNAPSHOT_ROOT)
                .join(format!(
                    "revision-{}",
                    shared_types::AgentRunId::generate().expect("unique name").to_hex()
                ))
                .to_str()
                .expect("path")
                .to_owned(),
        )
        .expect("record");
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(identity).expect("session"),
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

#[test]
fn invalid_snapshot_recovery_keeps_ownership_without_blocking_healthy_session() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let invalid_identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let healthy_identity = PreviewIdentity {
        pull_request_id: "33333333333333333333333333333333".to_owned(),
        ..invalid_identity.clone()
    };
    let invalid_session = begin_authorized_session(&store, invalid_identity.clone());
    let healthy_session = begin_authorized_session(&store, healthy_identity.clone());
    store
        .record_preview_snapshot(
            invalid_identity.clone(),
            invalid_session.generation,
            data.path().join("outside-snapshot-root").to_str().expect("path").to_owned(),
        )
        .expect("record invalid snapshot");
    let healthy_path = std::env::temp_dir()
        .canonicalize()
        .expect("temporary root")
        .join(git_engine::PREVIEW_SNAPSHOT_ROOT)
        .join(format!(
            "revision-{}",
            shared_types::AgentRunId::generate().expect("unique name").to_hex()
        ));
    store
        .record_preview_snapshot(
            healthy_identity.clone(),
            healthy_session.generation,
            healthy_path.to_str().expect("path").to_owned(),
        )
        .expect("record healthy snapshot");

    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(invalid_identity.clone()).expect("invalid outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    assert_eq!(
        service.session(healthy_identity).expect("healthy outcome"),
        PreviewSessionOutcome::Session(PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            guest_running: Some(false),
            snapshot_residue: Some(false),
            ..healthy_session
        })
    );
    let pending = store.list_preview_recovery_snapshots().expect("pending snapshots");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].identity, invalid_identity);
}

#[test]
fn failed_preview_without_cleanup_error_keeps_its_failure_state() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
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
    let service = PreviewService::new(Arc::clone(&store));
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    let failed = store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Failed,
            Some(shared_types::preview::PreviewFailure::Workspace),
            None,
            false,
        )
        .expect("fail");
    assert_eq!(
        service.session(identity).expect("outcome"),
        PreviewSessionOutcome::Session(PreviewSession {
            guest_running: Some(false),
            snapshot_residue: Some(false),
            ..failed
        })
    );
}

#[tokio::test]
async fn preview_identity_tracks_the_current_revision_and_scoped_proposal() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let worktree_root = tempfile::tempdir().expect("worktree root");
    let second_path = worktree_root.path().join("second");
    repository.worktree("second", &second_path, None).expect("second worktree");
    let common = git_engine::repository_identity(directory.path().to_str().expect("path"))
        .expect("common repository");
    let repository_identity =
        shared_types::RepositoryIdentity::from_directory(&common).expect("repository identity");
    let repository_id = store::RecordId::parse(&"11".repeat(store::RECORD_ID_LENGTH / "11".len()))
        .expect("repository id");
    let account_id = store::RecordId::parse(&"22".repeat(store::RECORD_ID_LENGTH / "22".len()))
        .expect("account id");
    let provider_id = store::RecordId::parse(&"33".repeat(store::RECORD_ID_LENGTH / "33".len()))
        .expect("provider id");
    let pull_id = store::RecordId::parse(&"44".repeat(store::RECORD_ID_LENGTH / "44".len()))
        .expect("pull request id");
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
    };
    let data = tempfile::tempdir().expect("app data");
    let mut connection =
        store::open_migrated(&store::sql_database_path(data.path())).expect("database");
    store::upsert_repository(&mut connection, &local).expect("repository row");
    store::upsert_provider_account(&mut connection, &account).expect("account row");
    store::upsert_provider_repository(&mut connection, &provider).expect("provider row");
    store::upsert_pull_request(&mut connection, &pull_request).expect("pull request row");
    store::persist_repository_provider_link(&mut connection, &local, &provider, 1).expect("link");
    drop(connection);
    let identity = PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: revision.to_string(),
    };
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.resolve_identity(&common, pull_id.as_str(), &revision.to_string()).await,
        PreviewIdentityOutcome::Identity(identity.clone())
    );
    assert_eq!(
        service.resolve_identity(&common, pull_id.as_str(), &"b".repeat(PREVIEW_OID_BYTES)).await,
        PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Revision)
    );
    let first_context = shared_types::repository_configuration::ResolutionContext {
        branch_name: Some(repository.head().expect("head").shorthand().expect("branch").to_owned()),
        worktree_identity: Some(
            shared_types::RepositoryIdentity::from_directory(directory.path())
                .expect("first worktree identity")
                .as_str()
                .to_owned(),
        ),
    };
    let proposal = proposal();
    service
        .save_proposals(
            identity.clone(),
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Worktree {
                    worktree_identity: first_context
                        .worktree_identity
                        .clone()
                        .expect("first identity"),
                },
                proposal: proposal.clone(),
            }],
            first_context,
        )
        .expect("scoped proposal");
    service
        .authorize(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorization");
    let outcome = service
        .start(shared_types::preview::StartPreviewRequest {
            repository_path: second_path.to_str().expect("second path").to_owned(),
            identity,
        })
        .await
        .expect("start outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration)
    );
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);
}

struct FakeGuestState {
    stopped: usize,
    refuse_stop: bool,
    guest_running_on_refusal: bool,
    exited: bool,
    logs: Vec<Vec<u8>>,
    logs_on_stop: Vec<Vec<u8>>,
}

struct FakeGuest {
    state: Mutex<FakeGuestState>,
    endpoint_available: AtomicBool,
}

impl FakeGuest {
    fn new() -> Self {
        Self {
            endpoint_available: AtomicBool::new(true),
            state: Mutex::new(FakeGuestState {
                stopped: 0,
                refuse_stop: false,
                guest_running_on_refusal: true,
                exited: false,
                logs: Vec::new(),
                logs_on_stop: Vec::new(),
            }),
        }
    }
}

impl PreviewGuest for FakeGuest {
    fn endpoint(&self) -> Option<String> {
        self.endpoint_available.load(Ordering::SeqCst).then(|| "http://127.0.0.1:3000".to_owned())
    }

    fn bootstrap_url(&self) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn stop(&self) -> PreviewGuestStop {
        let mut state = self.state.lock().expect("guest state");
        state.stopped += 1;
        let final_logs = std::mem::take(&mut state.logs_on_stop);
        state.logs.extend(final_logs);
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
        Ok(std::mem::take(&mut self.state.lock().expect("guest state").logs))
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
    launches: Mutex<Vec<PreviewLaunchRecord>>,
    refused: AtomicBool,
    readiness_refused: AtomicBool,
    double_record: AtomicBool,
    gate: Option<Arc<LaunchGate>>,
}

impl FakeLauncher {
    fn new() -> Self {
        Self {
            guest: Arc::new(FakeGuest::new()),
            launches: Mutex::new(Vec::new()),
            refused: AtomicBool::new(false),
            readiness_refused: AtomicBool::new(false),
            double_record: AtomicBool::new(false),
            gate: None,
        }
    }
}

impl PreviewGuestLauncher for FakeLauncher {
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
        if self.double_record.load(Ordering::SeqCst) {
            let root = snapshot_path.parent().expect("snapshot root");
            let ownership = agents::microvm::preview::PreviewVmOwnership {
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .expect("session id"),
                share_path: root.join(format!("gitvane-preview-{VM_SESSION_ID}")),
                scratch_path: root.join(VM_SESSION_ID).join("scratch.raw"),
                process_identity: None,
                launched: false,
            };
            record(ownership.clone())?;
            record(ownership)?;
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
        if self.refused.load(Ordering::SeqCst) {
            return Err(shared_errors::Error::Validation {
                reason: REGISTRATION_REFUSED.to_owned(),
            });
        }
        if self.readiness_refused.load(Ordering::SeqCst) {
            return Err(shared_errors::Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::Stream,
                reason: shared_errors::MicroVmRefusal::PreviewNotReady,
            });
        }
        Ok(Arc::clone(&self.guest) as Arc<dyn PreviewGuest>)
    }
}

struct FakeClock {
    time: Mutex<Instant>,
}

impl FakeClock {
    fn new() -> Self {
        Self { time: Mutex::new(Instant::now()) }
    }

    fn advance(&self, elapsed: Duration) {
        *self.time.lock().expect("clock") += elapsed;
    }
}

impl PreviewClock for FakeClock {
    fn now(&self) -> Instant {
        *self.time.lock().expect("clock")
    }
}

struct LaunchFixture {
    _repository: tempfile::TempDir,
    _data: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    service: Arc<PreviewService>,
    identity: PreviewIdentity,
    request: shared_types::preview::StartPreviewRequest,
}

fn launch_fixture(launcher: Arc<FakeLauncher>, clock: Arc<FakeClock>) -> LaunchFixture {
    launch_fixture_with_proposal(launcher, clock, proposal())
}

fn launch_fixture_with_proposal(
    launcher: Arc<FakeLauncher>,
    clock: Arc<FakeClock>,
    configured: PreviewProposal,
) -> LaunchFixture {
    let directory = tempfile::tempdir().expect("repository directory");
    let repository = Repository::init(directory.path()).expect("repository");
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
    };
    let data = tempfile::tempdir().expect("app data");
    let mut connection =
        store::open_migrated(&store::sql_database_path(data.path())).expect("database");
    store::upsert_repository(&mut connection, &local).expect("repository row");
    store::upsert_provider_account(&mut connection, &account).expect("account row");
    store::upsert_provider_repository(&mut connection, &provider).expect("provider row");
    store::upsert_pull_request(&mut connection, &pull_request).expect("pull request row");
    store::persist_repository_provider_link(&mut connection, &local, &provider, 1).expect("link");
    drop(connection);
    let identity = PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: revision.to_string(),
    };
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service =
        Arc::new(PreviewService::with_launcher_and_clock(Arc::clone(&store), launcher, clock));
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
    let request = shared_types::preview::StartPreviewRequest {
        repository_path: directory.path().to_str().expect("path").to_owned(),
        identity: identity.clone(),
    };
    LaunchFixture { _repository: directory, _data: data, store, service, identity, request }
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
    let mut unsupported = proposal();
    unsupported.install.executable = "unlisted-install".to_owned();
    let refused_launcher = Arc::new(FakeLauncher::new());
    let refused = launch_fixture_with_proposal(
        Arc::clone(&refused_launcher),
        Arc::new(FakeClock::new()),
        unsupported,
    );
    let outcome = refused.service.start(refused.request).await.expect("refused start");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Guest)
    );
    assert_eq!(refused_launcher.launches.lock().expect("launches").len(), 0);
}

#[tokio::test]
async fn host_readiness_failure_never_reports_running() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.readiness_refused.store(true, Ordering::SeqCst);
    let fixture = launch_fixture(launcher, Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start outcome");
    assert_eq!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::Guest));
    let stored = fixture.service.session(fixture.identity).expect("session");
    let PreviewSessionOutcome::Session(session) = stored else { panic!("session missing") };
    assert_eq!(session.phase, PreviewPhase::Failed);
    assert_eq!(session.failure, Some(PreviewFailure::Readiness));
    assert_eq!(session.endpoint, None);
}

#[tokio::test]
async fn guest_without_a_forwarded_endpoint_is_unavailable() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.guest.endpoint_available.store(false, Ordering::SeqCst);
    let fixture = launch_fixture(launcher, Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start outcome");
    assert_eq!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::Guest));
    let stored = fixture.service.session(fixture.identity).expect("session");
    let PreviewSessionOutcome::Session(session) = stored else { panic!("session missing") };
    assert_eq!(session.phase, PreviewPhase::Failed);
    assert_eq!(session.failure, Some(PreviewFailure::Readiness));
    assert_eq!(session.endpoint, None);
}

#[tokio::test]
async fn preview_ownership_record_failure_returns_storage_unavailable() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.double_record.store(true, Ordering::SeqCst);
    let fixture = launch_fixture(launcher, Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request).await.expect("start outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)
    );
    let session = fixture
        .store
        .get_preview_session(fixture.identity)
        .expect("stored session")
        .expect("session");
    assert_eq!(session.phase, PreviewPhase::Failed);
}

#[tokio::test]
async fn preview_logs_drop_oldest_bytes_and_report_dropped_count() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let mut guest = launcher.guest.state.lock().expect("guest");
    guest.logs.push(vec![b'a'; PREVIEW_LOG_CAPACITY_BYTES]);
    guest.logs.push(vec![b'b'; LOG_OVERFLOW_BYTES]);
    drop(guest);
    let PreviewSessionOutcome::Session(session) =
        fixture.service.session(fixture.identity.clone()).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(session.logs.len(), PREVIEW_LOG_CAPACITY_BYTES);
    assert_eq!(session.dropped_log_bytes, LOG_OVERFLOW_BYTES as u64);
    assert_eq!(
        &session.logs[PREVIEW_LOG_CAPACITY_BYTES - LOG_OVERFLOW_BYTES..],
        &[b'b'; LOG_OVERFLOW_BYTES]
    );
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
async fn explicit_preview_stop_drains_queued_guest_logs() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let final_output = b"final preview output".to_vec();
    launcher.guest.state.lock().expect("guest").logs.push(final_output.clone());
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity, generation).expect("stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(stopped.logs, final_output);
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
}

#[tokio::test]
async fn explicit_preview_stop_drains_output_arriving_during_guest_stop() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    {
        let mut guest = launcher.guest.state.lock().expect("guest");
        guest.logs.push(STOP_QUEUED_OUTPUT.to_vec());
        guest.logs_on_stop.push(STOP_FINAL_OUTPUT.to_vec());
    }
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity, generation).expect("stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(stopped.logs, [STOP_QUEUED_OUTPUT, STOP_FINAL_OUTPUT].concat());
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
}

#[tokio::test]
async fn completed_preview_logs_are_evicted_and_active_logs_share_budget() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    launcher.guest.state.lock().expect("guest").logs.push(vec![b'a'; PREVIEW_LOG_CAPACITY_BYTES]);
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity.clone(), generation).expect("first stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(stopped.logs.len(), PREVIEW_LOG_CAPACITY_BYTES);
    let second_identity = PreviewIdentity {
        pull_request_id: "55".repeat(store::RECORD_ID_LENGTH / 2),
        ..fixture.identity.clone()
    };
    let second_pull_request = store::PullRequestRecord {
        id: store::RecordId::parse(&second_identity.pull_request_id).expect("second id"),
        provider_repository_id: store::RecordId::parse(&second_identity.provider_repository_id)
            .expect("provider id"),
        remote_pull_request_id: "fixture-pr-2".to_owned(),
        number: 2,
        title: "second preview".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(&second_identity.revision).expect("head oid"),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
    };
    let mut connection =
        store::open_migrated(&store::sql_database_path(fixture._data.path())).expect("database");
    store::upsert_pull_request(&mut connection, &second_pull_request).expect("second pull request");
    drop(connection);
    let configured = proposal();
    let repository = Repository::open(fixture._repository.path()).expect("repository");
    fixture
        .service
        .save_proposals(
            second_identity.clone(),
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Repository,
                proposal: configured.clone(),
            }],
            shared_types::repository_configuration::ResolutionContext {
                branch_name: Some(
                    repository.head().expect("head").shorthand().expect("branch").to_owned(),
                ),
                worktree_identity: Some(
                    shared_types::RepositoryIdentity::from_directory(fixture._repository.path())
                        .expect("worktree identity")
                        .as_str()
                        .to_owned(),
                ),
            },
        )
        .expect("second proposal");
    fixture
        .service
        .authorize(
            second_identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: configured.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("second authorization");
    let request = shared_types::preview::StartPreviewRequest {
        repository_path: fixture._repository.path().to_str().expect("path").to_owned(),
        identity: second_identity.clone(),
    };
    let shared_types::preview::PreviewStartOutcome::Session(next) =
        fixture.service.start(request).await.expect("second start")
    else {
        panic!("second preview unavailable");
    };
    assert_eq!(next.logs.len(), 0);
    let PreviewSessionOutcome::Session(previous) =
        fixture.service.session(fixture.identity.clone()).expect("previous")
    else {
        panic!("previous unavailable");
    };
    assert_eq!(previous.logs.len(), 0);
    launcher.guest.state.lock().expect("guest").logs.push(vec![b'b'; PREVIEW_LOG_CAPACITY_BYTES]);
    let PreviewSessionOutcome::Session(full) =
        fixture.service.session(second_identity.clone()).expect("full log")
    else {
        panic!("full log unavailable");
    };
    assert_eq!(full.logs.len(), PREVIEW_LOG_CAPACITY_BYTES);
    let shared_types::preview::PreviewStartOutcome::Session(first_again) =
        fixture.service.start(fixture.request).await.expect("first restart")
    else {
        panic!("first restart unavailable");
    };
    let PreviewSessionOutcome::Session(bounded) =
        fixture.service.session(second_identity.clone()).expect("bounded log")
    else {
        panic!("bounded log unavailable");
    };
    assert_eq!(bounded.logs.len(), PREVIEW_LOG_CAPACITY_BYTES / 2);
    assert_eq!(bounded.dropped_log_bytes, (PREVIEW_LOG_CAPACITY_BYTES / 2) as u64);
    fixture.service.stop(fixture.identity, first_again.generation).expect("first restart stop");
    fixture.service.stop(second_identity, next.generation).expect("second stop");
}

#[test]
fn startup_reconciles_registered_vm_share_before_preview_session() {
    let fixture = launch_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
    let store = Arc::clone(&fixture.store);
    let session = store.begin_preview_session(fixture.identity.clone()).expect("session");
    store
        .advance_preview_session(
            fixture.identity.clone(),
            session.generation,
            PreviewPhase::Starting,
            None,
            None,
            false,
        )
        .expect("starting");
    let root = tempfile::tempdir().expect("scratch root");
    let root_path = root.path().canonicalize().expect("scratch root path");
    std::fs::set_permissions(&root_path, std::fs::Permissions::from_mode(SCRATCH_DIRECTORY_MODE))
        .expect("scratch root permissions");
    let share = root_path.join(format!("gitvane-preview-{VM_SESSION_ID}"));
    std::fs::create_dir(&share).expect("share");
    std::fs::set_permissions(&share, std::fs::Permissions::from_mode(SCRATCH_DIRECTORY_MODE))
        .expect("share permissions");
    std::fs::write(share.join("index.html"), b"snapshot").expect("share contents");
    store
        .record_preview_vm(
            fixture.identity.clone(),
            session.generation,
            VM_SESSION_ID.to_owned(),
            share.to_str().expect("share path").to_owned(),
            root_path
                .join(VM_SESSION_ID)
                .join("scratch.raw")
                .to_str()
                .expect("scratch path")
                .to_owned(),
        )
        .expect("record VM");
    let pending = store.list_preview_recovery_vms().expect("pending ownership");
    assert_eq!(pending.len(), 1);
    drop(store);
    drop(fixture.service);
    drop(fixture.store);
    let reopened = Arc::new(open_app_sql_store(fixture._data.path()).expect("reopen"));
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&reopened),
        Arc::new(FakeLauncher::new()),
        Arc::new(FakeClock::new()),
    );
    assert!(!share.exists());
    let records = reopened.list_preview_recovery_vms().expect("ownership records");
    assert_eq!(records.len(), 0);
    let PreviewSessionOutcome::Session(recovered) =
        service.session(fixture.identity).expect("recovered session")
    else {
        panic!("recovered session unavailable");
    };
    assert_eq!(recovered.phase, PreviewPhase::Stopped);
}

#[test]
fn failed_vm_recovery_keeps_ownership_without_blocking_healthy_session() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let missing_identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let healthy_identity = PreviewIdentity {
        pull_request_id: "33333333333333333333333333333333".to_owned(),
        ..missing_identity.clone()
    };
    let missing_session = begin_authorized_session(&store, missing_identity.clone());
    let healthy_session = begin_authorized_session(&store, healthy_identity.clone());
    for session in [&missing_session, &healthy_session] {
        store
            .advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Starting,
                None,
                None,
                false,
            )
            .expect("starting");
    }
    let missing_root = data.path().join("missing-scratch");
    store
        .record_preview_vm(
            missing_identity.clone(),
            missing_session.generation,
            VM_SESSION_ID.to_owned(),
            missing_root
                .join(format!("gitvane-preview-{VM_SESSION_ID}"))
                .to_str()
                .expect("share")
                .to_owned(),
            missing_root
                .join(VM_SESSION_ID)
                .join("scratch.raw")
                .to_str()
                .expect("scratch")
                .to_owned(),
        )
        .expect("record missing VM");
    let healthy_root = tempfile::tempdir().expect("healthy scratch root");
    let healthy_root_path = healthy_root.path().canonicalize().expect("healthy root");
    std::fs::set_permissions(
        &healthy_root_path,
        std::fs::Permissions::from_mode(SCRATCH_DIRECTORY_MODE),
    )
    .expect("healthy scratch root permissions");
    let healthy_share = healthy_root_path.join(format!("gitvane-preview-{VM_SESSION_ID}"));
    std::fs::create_dir(&healthy_share).expect("healthy share");
    std::fs::set_permissions(
        &healthy_share,
        std::fs::Permissions::from_mode(SCRATCH_DIRECTORY_MODE),
    )
    .expect("share permissions");
    store
        .record_preview_vm(
            healthy_identity.clone(),
            healthy_session.generation,
            VM_SESSION_ID.to_owned(),
            healthy_share.to_str().expect("share").to_owned(),
            healthy_root_path
                .join(VM_SESSION_ID)
                .join("scratch.raw")
                .to_str()
                .expect("scratch")
                .to_owned(),
        )
        .expect("record healthy VM");

    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(missing_identity.clone()).expect("missing outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    assert_eq!(
        service.session(healthy_identity.clone()).expect("healthy outcome"),
        PreviewSessionOutcome::Session(PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            cleanup_error: true,
            ..healthy_session
        })
    );
    assert!(!healthy_share.exists());
    let pending = store.list_preview_recovery_vms().expect("ownership records");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].identity, missing_identity);
}

#[tokio::test]
async fn idle_preview_stops_guest_and_removes_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    let clock = Arc::new(FakeClock::new());
    let (fixture, _) = running_fixture(Arc::clone(&launcher), Arc::clone(&clock)).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    clock.advance(PREVIEW_IDLE_TIMEOUT);
    tokio::time::timeout(MONITOR_TEST_DEADLINE, async {
        while snapshot.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("idle monitor");
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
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
async fn launch_refusal_fails_session_and_removes_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.refused.store(true, Ordering::SeqCst);
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request).await.expect("start outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Guest)
    );
    let PreviewSessionOutcome::Session(failed) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.failure, Some(shared_types::preview::PreviewFailure::Start));
    let launches = launcher.launches.lock().expect("launches");
    assert_eq!(launches.len(), 1);
    assert!(!launches[0].snapshot_path.parent().expect("snapshot").exists());
}

#[tokio::test]
async fn guest_exit_before_running_fails_and_removes_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.guest.state.lock().expect("guest").exited = true;
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request).await.expect("start outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Guest)
    );
    let PreviewSessionOutcome::Session(failed) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.failure, Some(shared_types::preview::PreviewFailure::Guest));
    let launches = launcher.launches.lock().expect("launches");
    assert_eq!(launches.len(), 1);
    assert!(!launches[0].snapshot_path.parent().expect("snapshot").exists());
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
