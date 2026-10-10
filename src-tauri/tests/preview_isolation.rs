use std::{
    fs,
    future::Future,
    path::PathBuf,
    sync::Mutex,
    task::{Context, Waker},
};

use ngg::error::{IpcError, IpcErrorCode};
use ngg::preview_commands::{
    PREVIEW_WEBVIEW_LABEL_PREFIX, PreviewBounds, PreviewOpenRegistry, PreviewSessionKey,
    PreviewWebviewOwner, await_preview_installation, clamp_preview_bounds,
    preview_installation_is_current, preview_navigation_allowed, preview_repository_admission,
    preview_route_probe_availability, preview_route_url, preview_session_is_live,
    preview_session_key, validate_preview_start_request,
};
use shared_types::preview::{
    PREVIEW_OID_BYTES, PreviewConnection, PreviewIdentity, PreviewPhase, PreviewSession,
    StartPreviewRequest,
};

const CAPABILITY_DIRECTORY: &str = "capabilities";
const CAPABILITY_FILE_COUNT: usize = 2;
const REGISTERED_CHILD_COUNT: usize = 1;
const MAIN_WEBVIEW: &str = "main";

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
    assert!(opener.contains("preview_installation_is_current(&state.open, &key, &registration)"));
    assert!(opener.contains("webview.navigate(bootstrap)"));
    #[cfg(target_os = "linux")]
    {
        assert!(webview_source.contains("self.0.inner().connect_permission_request"));
        assert!(opener.contains(
            "register_preview_permission_handler(&WebkitPreviewPermissionPlatform(platform))"
        ));
    }
    #[cfg(target_os = "macos")]
    {
        assert!(opener.contains("install_preview_permission_handler(platform)"));
        assert!(
            opener.contains(
                "builder.initialization_script_for_all_frames(PREVIEW_PERMISSION_SCRIPT)"
            )
        );
    }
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

#[test]
fn preview_cleanup_borrows_named_registry_guards() {
    let source = include_str!("../src/preview_commands.rs");
    let calls = source.matches("close_registered(&mut state,").count();
    assert!(calls > 0);
    assert!(!source.contains("&mut webviews.inner.lock()"));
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

#[cfg(target_os = "macos")]
#[test]
fn preview_delegate_initializes_ivars_and_handles_nil_init() {
    let source = include_str!("../src/preview_commands.rs");
    assert!(source.contains("Self::alloc(mtm).set_ivars(())"));
    assert!(source.contains("let initialized: Option<Retained<Self>>"));
    assert!(source.contains("initialized.ok_or_else(refused)"));
    assert!(source.contains("PreviewPermissionDelegate::new(mtm)?"));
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
