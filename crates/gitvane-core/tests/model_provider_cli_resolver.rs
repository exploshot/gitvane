use gitvane_core::model_providers::{
    cli_search_paths_in, guest_cli_availabilities, guest_cli_layer_availability, resolve_cli_in,
    tool_availabilities_for_backend, tool_availability_for_settings,
    tool_availability_for_settings_from_resolution, tool_available_from_resolution,
};
use shared_errors::{Error, GuestImageProbeFailure, MicroVmRefusal, MicroVmStage};
use shared_types::account_registry::AccountToolKind;
use shared_types::agent_runtime::IsolationClass;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use workspace_runtime::guest_layers::{CLAUDE_CODE_LAYER_NAME, CODEX_LAYER_NAME, GuestLayerStatus};

const GUEST_INSTALLED_INDEX: &str = "guest-layers/installed-v2.json";

#[test]
fn resolver_requires_an_absolute_executable_regular_file() {
    let fixture = tempfile::tempdir().expect("fixture");
    let directory = fixture.path().join("bin");
    let fallback_directory = fixture.path().join("fallback");
    fs::create_dir(&directory).expect("bin directory");
    fs::create_dir(&fallback_directory).expect("fallback directory");
    let program = directory.join("codex");
    let fallback = fallback_directory.join("codex");
    fs::write(&program, b"#!/bin/sh\n").expect("program");
    fs::write(&fallback, b"#!/bin/sh\n").expect("fallback");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).expect("nonexecutable");
    fs::set_permissions(&fallback, fs::Permissions::from_mode(0o755)).expect("fallback executable");
    let directories = vec![PathBuf::from("relative"), directory.clone(), fallback_directory];
    assert_eq!(directories.len(), 3);
    assert_eq!(resolve_cli_in("codex", &directories), Some(fallback.clone()));
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    assert_eq!(resolve_cli_in("codex", &directories), Some(program.clone()));
    assert_eq!(resolve_cli_in("../codex", &directories), None);
    fs::remove_file(&fallback).expect("remove fallback");
    fs::remove_file(&program).expect("remove executable");
    fs::create_dir(&program).expect("directory in executable position");
    assert_eq!(resolve_cli_in("codex", &directories), None);
}

#[test]
fn launch_search_paths_include_login_shell_and_standard_directories() {
    let fixture = tempfile::tempdir().expect("fixture");
    let process = fixture.path().join("process");
    let shell = fixture.path().join("shell");
    fs::create_dir(&process).expect("process directory");
    fs::create_dir(&shell).expect("shell directory");
    let executable = shell.join("codex");
    fs::write(&executable, b"#!/bin/sh\n").expect("shell executable");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("shell permissions");
    let process_path = std::env::join_paths([&process]).expect("process path");
    let paths = cli_search_paths_in(
        Some(&process_path),
        std::slice::from_ref(&shell),
        Some(fixture.path()),
    );
    assert_eq!(paths.len(), 9);
    assert_eq!(paths[0], process);
    assert_eq!(paths[1], shell);
    assert_eq!(paths[2], PathBuf::from("/opt/homebrew/bin"));
    assert_eq!(paths[3], PathBuf::from("/usr/local/bin"));
    assert_eq!(paths[4], fixture.path().join(".local/bin"));
    assert_eq!(resolve_cli_in("codex", &paths), Some(executable));
}

#[test]
fn availability_propagates_shell_path_failure() {
    let failure = Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::LaunchPathDiscoveryFailed(GuestImageProbeFailure::TimedOut),
    };
    assert!(matches!(
        tool_available_from_resolution(Err(failure)),
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::LaunchPathDiscoveryFailed(GuestImageProbeFailure::TimedOut),
            ..
        })
    ));
    assert!(
        tool_available_from_resolution(Ok(Some(PathBuf::from("/bin/true"))))
            .expect("installed CLI")
    );
    assert!(!tool_available_from_resolution(Ok(None)).expect("missing CLI"));
    assert!(matches!(
        tool_available_from_resolution(Err(Error::ModelProviderLoginFailed)),
        Err(Error::ModelProviderLoginFailed)
    ));
}

#[test]
fn settings_availability_preserves_unknown_other_cli_and_typed_errors() {
    let failure = Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::LaunchPathDiscoveryFailed(GuestImageProbeFailure::TimedOut),
    };
    let codex_installed =
        tool_availability_for_settings_from_resolution(Ok(Some(PathBuf::from("/bin/true"))))
            .expect("installed Codex");
    assert_eq!(codex_installed, Some(true));
    assert_eq!(
        tool_availability_for_settings_from_resolution(Err(failure)).expect("unknown CLI status"),
        None
    );
    assert_eq!(
        tool_availability_for_settings_from_resolution(Ok(None)).expect("missing CLI status"),
        Some(false)
    );
    assert!(matches!(
        tool_availability_for_settings_from_resolution(Err(Error::ModelProviderLoginFailed)),
        Err(Error::ModelProviderLoginFailed)
    ));
}

fn layer_status(name: &str, installed: bool, corrupt: bool) -> GuestLayerStatus {
    GuestLayerStatus {
        name: name.to_owned(),
        installed,
        corrupt,
        fetching: false,
        sha256: None,
        bytes: None,
        version: None,
        shipped_bytes: None,
        installed_bytes: None,
        pinned_digest: String::new(),
    }
}

#[test]
fn guest_availability_follows_each_installed_cli_layer() {
    let statuses = [
        layer_status(CODEX_LAYER_NAME, true, false),
        layer_status(CLAUDE_CODE_LAYER_NAME, false, false),
    ];
    let population = statuses.len();
    assert_eq!(population, 2);
    let codex = guest_cli_layer_availability(AccountToolKind::Codex, &statuses).expect("codex");
    let claude =
        guest_cli_layer_availability(AccountToolKind::ClaudeCode, &statuses).expect("claude");
    assert_eq!(codex, Some(true));
    assert_eq!(claude, Some(false));
    assert_eq!(guest_cli_availabilities(&statuses).expect("snapshot"), (codex, claude));
}

#[test]
fn guest_availability_rejects_a_corrupt_layer_and_fails_on_an_absent_one() {
    let corrupt = [layer_status(CODEX_LAYER_NAME, true, true)];
    assert_eq!(
        guest_cli_layer_availability(AccountToolKind::Codex, &corrupt).expect("corrupt codex"),
        Some(false)
    );
    assert!(matches!(
        guest_cli_layer_availability(AccountToolKind::ClaudeCode, &corrupt),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerUnavailable, .. })
    ));
    assert!(matches!(
        guest_cli_availabilities(&corrupt),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerUnavailable, .. })
    ));
}

#[tokio::test]
async fn host_executable_decides_availability_for_every_host_backend() {
    let backends = [Some(IsolationClass::OsSandbox), Some(IsolationClass::DirectProcess), None];
    assert_eq!(backends.len(), 3);
    let host = (
        tool_availability_for_settings(AccountToolKind::Codex).expect("host Codex"),
        tool_availability_for_settings(AccountToolKind::ClaudeCode).expect("host Claude Code"),
    );
    for backend in backends {
        let reported =
            tool_availabilities_for_backend(backend, None).await.expect("backend status");
        assert_eq!(reported, host);
    }
}

#[tokio::test]
async fn micro_vm_availability_reads_the_guest_root() {
    let root = tempfile::tempdir().expect("guest root");
    let absent = tool_availabilities_for_backend(Some(IsolationClass::MicroVm), None)
        .await
        .expect("unknown guest root");
    assert_eq!(absent, (None, None));
    let reported =
        tool_availabilities_for_backend(Some(IsolationClass::MicroVm), Some(root.path()))
            .await
            .expect("empty guest root");
    assert_eq!(reported, (Some(false), Some(false)));
}

#[tokio::test]
async fn micro_vm_availability_propagates_an_invalid_guest_cache_index() {
    let root = tempfile::tempdir().expect("guest root");
    let cache_root = root.path().join("guest-layers");
    fs::create_dir(&cache_root).expect("cache root");
    fs::write(root.path().join(GUEST_INSTALLED_INDEX), b"invalid index")
        .expect("invalid cache index");
    assert!(matches!(
        tool_availabilities_for_backend(Some(IsolationClass::MicroVm), Some(root.path())).await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
    ));
}
