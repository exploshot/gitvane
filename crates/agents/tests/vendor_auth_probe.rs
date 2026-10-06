use agents::{resolve_vendor_cli, vendor_auth_probe};
use shared_types::account_registry::AccountToolKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[cfg(unix)]
fn executable(directory: &Path) -> PathBuf {
    let path = directory.join("fake-codex");
    std::fs::write(
        &path,
        b"#!/bin/sh\n[ \"$CODEX_HOME\" = \"$HOME\" ] && [ \"$CODEX_HOME\" = \"$XDG_CONFIG_HOME\" ] && [ \"$1\" = login ] && [ \"$2\" = status ]\n",
    )
    .expect("fake cli");
    let mut permissions = std::fs::metadata(&path).expect("cli metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&path, permissions).expect("cli permissions");
    path.canonicalize().expect("canonical cli")
}

#[cfg(unix)]
#[tokio::test]
async fn vendor_auth_process_runs_through_the_agents_boundary() {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account");
    std::fs::create_dir(&profile).expect("profile");
    let cli_dir = tempfile::tempdir().expect("cli directory");
    let cli = executable(cli_dir.path());
    let result = vendor_auth_probe(AccountToolKind::Codex, &root_path, &profile, &cli).await;
    assert!(result.expect("probe result"));
}

#[cfg(unix)]
#[tokio::test]
async fn vendor_auth_probe_rejects_symlinked_profile_directory() {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let outside = tempfile::tempdir().expect("external profile");
    let profile = root_path.join("account");
    std::os::unix::fs::symlink(outside.path(), &profile).expect("profile symlink");
    let cli_dir = tempfile::tempdir().expect("cli directory");
    let cli = executable(cli_dir.path());
    let result = vendor_auth_probe(AccountToolKind::Codex, &root_path, &profile, &cli).await;
    assert!(result.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn vendor_auth_probe_rejects_noncanonical_profile_directory() {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account");
    std::fs::create_dir(&profile).expect("profile");
    std::fs::create_dir(root.path().join("intermediate")).expect("intermediate directory");
    let noncanonical = root_path.join("intermediate/../account");
    let cli_dir = tempfile::tempdir().expect("cli directory");
    let cli = executable(cli_dir.path());
    let result = vendor_auth_probe(AccountToolKind::Codex, &root_path, &noncanonical, &cli).await;
    assert!(result.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn vendor_auth_probe_reports_spawn_failure_without_process_output() {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account");
    std::fs::create_dir(&profile).expect("profile");
    let result = vendor_auth_probe(
        AccountToolKind::Codex,
        &root_path,
        &profile,
        Path::new("/missing/vendor-cli"),
    )
    .await;
    assert!(result.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn vendor_auth_probe_rejects_writable_executable_ancestor() {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account");
    std::fs::create_dir(&profile).expect("profile");
    let cli_dir = tempfile::tempdir().expect("cli directory");
    let cli = executable(cli_dir.path());
    let mut permissions =
        std::fs::metadata(cli_dir.path()).expect("directory metadata").permissions();
    permissions.set_mode(0o777);
    std::fs::set_permissions(cli_dir.path(), permissions).expect("directory permissions");
    let result = vendor_auth_probe(AccountToolKind::Codex, &root_path, &profile, &cli).await;
    assert!(result.is_err());
}

#[cfg(unix)]
#[test]
fn vendor_cli_resolution_rejects_project_path_executable() {
    let cli_dir = tempfile::tempdir().expect("cli directory");
    let cli = cli_dir.path().join("codex");
    std::fs::write(&cli, b"#!/bin/sh\nexit 0\n").expect("cli");
    let mut permissions = std::fs::metadata(&cli).expect("cli metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&cli, permissions).expect("cli permissions");
    let previous = std::env::var_os("PATH");
    let mut search_paths = vec![cli_dir.path().to_path_buf()];
    if let Some(path) = previous.as_ref() {
        search_paths.extend(std::env::split_paths(path));
    }
    let search_path = std::env::join_paths(search_paths).expect("search path");
    unsafe { std::env::set_var("PATH", search_path) };
    let result = resolve_vendor_cli(AccountToolKind::Codex);
    match previous {
        Some(path) => unsafe { std::env::set_var("PATH", path) },
        None => unsafe { std::env::remove_var("PATH") },
    }
    assert!(result.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn vendor_auth_probe_rejects_symlinked_profile_ancestor() {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let actual = root_path.join("actual");
    std::fs::create_dir(&actual).expect("actual directory");
    std::fs::create_dir(actual.join("account")).expect("profile");
    let alias = root_path.join("alias");
    std::os::unix::fs::symlink(&actual, &alias).expect("alias");
    let profile = alias.join("account");
    let cli_dir = tempfile::tempdir().expect("cli directory");
    let cli = executable(cli_dir.path());
    let result = vendor_auth_probe(AccountToolKind::Codex, &alias, &profile, &cli).await;
    assert!(result.is_err());
}
