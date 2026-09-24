mod common;

use std::{fs, path::Path, process::Command};

use common::{
    bare_remote::{BareRemoteFixture, MAIN_REF, ORIGIN},
    commit_all, install_pre_push_hook, write_file,
};
use git_engine::{
    delete_remote_branch, push_branch, CredentialRequest, CredentialSource,
    DeleteRemoteBranchRequest, GitCredential, PushRequest,
};
use shared_errors::{Error, Result};

const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const MASTER_REF: &str = "refs/heads/master";
const CODE_FILE: &str = "src/change.rs";
const DOC_FILE: &str = "docs/change.md";
const CONTENT: &str = "changed\n";
const MORE_CONTENT: &str = "changed again\n";
const COMMIT_MESSAGE: &str = "change";
const GATE_GREEN: &str = "GATE GREEN\n";
const GATE_RED: &str = "GATE RED\n";
const GATE_LOG: &str = ".gate.log";
const GATE_SHA: &str = ".gate.sha";
const HOOK_INPUT: &str = "hook-input";
const HOOK_ARGS: &str = "hook-args";
const TRACKED_HOOK: &str = ".claude/hooks/git/pre-push";
const TRUSTED_SCRIPT: &str = "#!/usr/bin/env python3\nraise SystemExit(0)\n";
const FAILING_SCRIPT: &str = "#!/usr/bin/env python3\nraise SystemExit(1)\n";
const CAPTURE_SCRIPT: &str = "#!/usr/bin/env python3\nimport pathlib, sys\npathlib.Path('hook-input').write_text(sys.stdin.read())\npathlib.Path('hook-args').write_text('\\n'.join(sys.argv[1:]) + '\\n')\n";
const PYTHON_PROBE_ENV: &str = "NGG_PYTHON_PROBE";
const NIX_PYTHON_ENV: &str = "GITVANE_PYTHON";
const UNSHAPED_PYTHON_ENV: &str = "NGG_UNSHAPED_PYTHON";
const SYMLINK_PYTHON_ENV: &str = "NGG_SYMLINK_PYTHON";

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::Validation { reason: "unexpected credential request".to_owned() })
    }
}

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn request(branch: &str, force: bool) -> PushRequest {
    PushRequest { remote_name: ORIGIN.to_owned(), branch_name: branch.to_owned(), force }
}

fn fixture_with_topic(remote_branch: bool, file: &str) -> BareRemoteFixture {
    let fixture = BareRemoteFixture::new("pre-push-hook");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    fixture.local.reference(TOPIC_REF, base, true, COMMIT_MESSAGE).unwrap();
    fixture.local.set_head(TOPIC_REF).unwrap();
    if remote_branch {
        fixture.remote.reference(TOPIC_REF, base, true, COMMIT_MESSAGE).unwrap();
    }
    write_file(fixture.local.workdir().unwrap(), file, CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(file)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, COMMIT_MESSAGE, Some(base));
    fixture
}

fn use_repository_hook(fixture: &BareRemoteFixture) {
    let hooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/hooks/git");
    let script = fs::read_to_string(hooks.join("pre-push")).unwrap();
    track_hook(fixture, &script);
    install_tracked_hook(fixture, &script);
}

fn install_tracked_hook(fixture: &BareRemoteFixture, script: &str) {
    let root = fixture.local.workdir().unwrap();
    let installed = install_pre_push_hook(&fixture.local, script);
    let tracked = root.join(TRACKED_HOOK);
    fs::rename(installed, &tracked).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", ".claude/hooks/git").unwrap();
}

fn track_hook(fixture: &BareRemoteFixture, script: &str) {
    let root = fixture.local.workdir().unwrap();
    write_file(root, TRACKED_HOOK, script);
    let parent = fixture.local.head().unwrap().target().unwrap();
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(TRACKED_HOOK)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, COMMIT_MESSAGE, Some(parent));
}

fn gate(fixture: &BareRemoteFixture, verdict: &str, sha: &str) {
    let root = fixture.local.workdir().unwrap();
    fs::write(root.join(GATE_LOG), verdict).unwrap();
    fs::write(root.join(GATE_SHA), format!("{sha}\n")).unwrap();
}

fn refused(fixture: &BareRemoteFixture, branch: &str, force: bool) {
    let error = push_branch(repo_path(fixture), &request(branch, force), &NoCredentials)
        .expect_err("pre-push must refuse the update");
    assert!(matches!(error, Error::Validation { reason } if reason.contains("pre-push")));
}

#[test]
fn configured_hook_receives_git_stdin_and_remote_arguments() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, CAPTURE_SCRIPT);
    install_pre_push_hook(&fixture.local, CAPTURE_SCRIPT);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    let root = fixture.local.workdir().unwrap();
    assert_eq!(
        fs::read_to_string(root.join(HOOK_INPUT)).unwrap(),
        format!("{TOPIC_REF} {local} {TOPIC_REF} {before}\n")
    );
    assert_eq!(
        fs::read_to_string(root.join(HOOK_ARGS)).unwrap(),
        format!("{ORIGIN}\n{}\n", fixture.local.find_remote(ORIGIN).unwrap().url().unwrap())
    );
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn relative_core_hooks_path_is_resolved_from_the_worktree() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, FAILING_SCRIPT);
    let root = fixture.local.workdir().unwrap();
    let hooks = root.join(".local-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let installed = install_pre_push_hook(&fixture.local, FAILING_SCRIPT);
    fs::rename(installed, hooks.join("pre-push")).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", ".local-hooks").unwrap();
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn substituted_tracked_hook_is_refused_against_the_head_blob() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    install_tracked_hook(&fixture, "#!/bin/sh\nexit 0\n");
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn other_repository_hook_without_a_head_blob_runs_without_python() {
    if std::env::var_os(PYTHON_PROBE_ENV).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("other_repository_hook_without_a_head_blob_runs_without_python")
            .env(PYTHON_PROBE_ENV, "1")
            .env_remove(NIX_PYTHON_ENV)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let fixture = fixture_with_topic(true, CODE_FILE);
    let marker = fixture.local.workdir().unwrap().join("unpinned-hook-ran");
    install_pre_push_hook(
        &fixture.local,
        &format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    );
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    assert!(marker.exists());
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn other_configured_hook_runs_without_pin_even_when_head_has_tracked_hook() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    let marker = fixture.local.workdir().unwrap().join("other-hook-ran");
    install_pre_push_hook(
        &fixture.local,
        &format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    );
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    assert!(marker.exists());
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn tracked_hook_without_python_refuses_and_names_the_variable() {
    if std::env::var_os(PYTHON_PROBE_ENV).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("tracked_hook_without_python_refuses_and_names_the_variable")
            .env(PYTHON_PROBE_ENV, "1")
            .env_remove(NIX_PYTHON_ENV)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    install_tracked_hook(&fixture, TRUSTED_SCRIPT);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let error = push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials)
        .expect_err("tracked hook must require GITVANE_PYTHON");
    assert!(matches!(error, Error::Validation { reason } if reason.contains(NIX_PYTHON_ENV)));
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn no_hook_and_no_head_blob_allows_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    fs::remove_file(fixture.local.path().join("hooks/pre-push")).unwrap();
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[cfg(unix)]
#[test]
fn python_on_path_cannot_run_the_tracked_hook() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var_os(PYTHON_PROBE_ENV).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("python_on_path_cannot_run_the_tracked_hook")
            .env(PYTHON_PROBE_ENV, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    install_tracked_hook(&fixture, TRUSTED_SCRIPT);
    let pinned_python = std::env::var_os(NIX_PYTHON_ENV).expect("pinned Python must be configured");
    assert!(Path::new(&pinned_python).starts_with("/nix/store/"));
    assert!(Command::new(&pinned_python).arg("--version").status().unwrap().success());
    std::env::set_var(NIX_PYTHON_ENV, &pinned_python);
    let root = fixture.local.workdir().unwrap();
    let bin = root.join("substituted-bin");
    fs::create_dir_all(&bin).unwrap();
    let marker = root.join("substituted-python-ran");
    let fake_python = bin.join("python3");
    fs::write(&fake_python, format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display())).unwrap();
    fs::set_permissions(&fake_python, fs::Permissions::from_mode(0o755)).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let mut altered_path = bin.into_os_string();
    altered_path.push(":");
    altered_path.push(&original_path);
    std::env::set_var("PATH", altered_path);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    std::env::set_var("PATH", original_path);
    assert!(!marker.exists());
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[cfg(unix)]
#[test]
fn invalid_python_paths_are_refused() {
    use std::os::unix::fs::symlink;

    if std::env::var_os(PYTHON_PROBE_ENV).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("invalid_python_paths_are_refused")
            .env(PYTHON_PROBE_ENV, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    install_tracked_hook(&fixture, TRUSTED_SCRIPT);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let pinned = Path::new(&std::env::var_os(NIX_PYTHON_ENV).unwrap()).to_path_buf();
    assert!(pinned.starts_with("/nix/store/"));
    assert!(Command::new(&pinned).arg("--version").status().unwrap().success());
    let outside_link = fixture.local.workdir().unwrap().join("outside-python");
    symlink(&pinned, &outside_link).unwrap();
    let suffix = pinned.strip_prefix("/nix/store").unwrap();
    let parent_path = Path::new("/nix/store/../store").join(suffix);
    let unshaped = Path::new(&std::env::var_os(UNSHAPED_PYTHON_ENV).unwrap()).to_path_buf();
    assert!(unshaped.starts_with("/nix/store/"));
    assert!(Command::new(&unshaped).arg("--version").status().unwrap().success());
    let symlink = Path::new(&std::env::var_os(SYMLINK_PYTHON_ENV).unwrap()).to_path_buf();
    assert!(symlink.starts_with("/nix/store/"));
    assert!(fs::symlink_metadata(&symlink).unwrap().file_type().is_symlink());
    let assert_invalid = |invalid| {
        std::env::set_var(NIX_PYTHON_ENV, invalid);
        let error = push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials)
            .expect_err("invalid interpreter path must be refused");
        assert!(matches!(error, Error::Validation { reason } if reason.contains(NIX_PYTHON_ENV)));
        assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
    };
    assert_invalid(outside_link);
    assert_invalid(parent_path);
    assert_invalid(unshaped);
    assert_invalid(symlink);
}

#[test]
fn missing_hook_refuses_without_moving_the_remote_ref() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    install_tracked_hook(&fixture, TRUSTED_SCRIPT);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    fs::remove_file(fixture.local.workdir().unwrap().join(TRACKED_HOOK)).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn failing_hook_refuses_without_moving_the_remote_ref() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, FAILING_SCRIPT);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    install_pre_push_hook(&fixture.local, FAILING_SCRIPT);
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn non_executable_hook_refuses_without_moving_the_remote_ref() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let hook = fixture.local.path().join("hooks/pre-push");
    fs::set_permissions(hook, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn protected_main_ref_is_refused_even_with_a_green_gate() {
    let fixture = BareRemoteFixture::new("pre-push-main");
    use_repository_hook(&fixture);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), CODE_FILE, CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(CODE_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    let local = commit_all(&fixture.local, COMMIT_MESSAGE, Some(before));
    gate(&fixture, GATE_GREEN, &local.to_string());
    refused(&fixture, "main", false);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), before);
}

#[test]
fn remote_branch_delete_is_refused_by_the_hook() {
    let fixture = BareRemoteFixture::new("pre-push-delete");
    use_repository_hook(&fixture);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let request = DeleteRemoteBranchRequest {
        remote_name: ORIGIN.to_owned(),
        branch_name: "main".to_owned(),
        expected_remote_oid: before.to_string(),
    };
    let error = delete_remote_branch(repo_path(&fixture), &request, &NoCredentials)
        .expect_err("deletion must be refused");
    assert!(matches!(error, Error::Validation { reason } if reason.contains("pre-push")));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), before);
}

#[test]
fn protected_master_ref_is_refused() {
    let fixture = BareRemoteFixture::new("pre-push-master");
    use_repository_hook(&fixture);
    let local = fixture.local.refname_to_id(MAIN_REF).unwrap();
    fixture.local.reference(MASTER_REF, local, true, COMMIT_MESSAGE).unwrap();
    refused(&fixture, "master", false);
    assert!(fixture.remote.refname_to_id(MASTER_REF).is_err());
}

#[test]
fn forced_non_fast_forward_is_refused_by_the_hook() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    use_repository_hook(&fixture);
    let remote = fixture.advance_remote();
    fixture.remote.reference(TOPIC_REF, remote, true, COMMIT_MESSAGE).unwrap();
    fixture.local.find_remote(ORIGIN).unwrap().fetch(&[TOPIC_REF], None, None).unwrap();
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    gate(&fixture, GATE_GREEN, &local.to_string());
    refused(&fixture, TOPIC, true);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), remote);
}

#[test]
fn missing_gate_refuses_a_code_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    use_repository_hook(&fixture);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn red_gate_refuses_a_code_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    use_repository_hook(&fixture);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    gate(&fixture, GATE_RED, &local.to_string());
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn gate_sha_for_another_commit_refuses_a_code_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    use_repository_hook(&fixture);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    gate(&fixture, GATE_GREEN, &before.to_string());
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn green_gate_for_the_pushed_sha_allows_a_code_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    use_repository_hook(&fixture);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    gate(&fixture, GATE_GREEN, &local.to_string());
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn docs_only_range_can_push_without_gate() {
    let fixture = fixture_with_topic(true, DOC_FILE);
    use_repository_hook(&fixture);
    let baseline = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    gate(&fixture, GATE_GREEN, &baseline.to_string());
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    let root = fixture.local.workdir().unwrap();
    fs::remove_file(root.join(GATE_LOG)).unwrap();
    fs::remove_file(root.join(GATE_SHA)).unwrap();
    write_file(root, DOC_FILE, MORE_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(DOC_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, COMMIT_MESSAGE, Some(baseline));
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials).unwrap();
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn new_docs_only_branch_still_requires_a_gate() {
    let fixture = fixture_with_topic(false, DOC_FILE);
    use_repository_hook(&fixture);
    refused(&fixture, TOPIC, false);
    assert!(fixture.remote.refname_to_id(TOPIC_REF).is_err());
}
