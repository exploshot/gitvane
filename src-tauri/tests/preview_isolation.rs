use std::{fs, path::PathBuf};

use ngg::error::{IpcError, IpcErrorCode};
use ngg::preview_commands::{
    PREVIEW_WEBVIEW_LABEL_PREFIX, PreviewBounds, PreviewSessionKey, PreviewWebviewOwner,
    clamp_preview_bounds, preview_navigation_allowed, preview_repository_admission,
    preview_route_probe_availability, preview_route_url, preview_session_is_live,
    preview_session_key, validate_preview_start_request,
};
use shared_types::preview::{
    PREVIEW_OID_BYTES, PreviewConnection, PreviewIdentity, PreviewPhase, PreviewSession,
    StartPreviewRequest,
};

const CAPABILITY_DIRECTORY: &str = "capabilities";
const CAPABILITY_FILE_COUNT: usize = 2;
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
    assert!(webview_source.contains(".on_new_window(|_, _| NewWindowResponse::Deny)"));
    assert!(webview_source.contains(".on_download(|_, _| false)"));
    assert!(webview_source.contains(".bootstrap_url(&key.identity, key.generation)"));
    assert!(webview_source.contains("WebviewUrl::External(bootstrap)"));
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
