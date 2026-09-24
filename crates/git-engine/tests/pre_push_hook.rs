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
const COMMIT_MESSAGE: &str = "change";
const GATE_GREEN: &str = "GATE GREEN\n";
const GATE_RED: &str = "GATE RED\n";
const GATE_LOG: &str = ".gate.log";
const GATE_SHA: &str = ".gate.sha";
const HOOK_INPUT: &str = "hook-input";
const HOOK_ARGS: &str = "hook-args";
const TRACKED_HOOK: &str = ".claude/hooks/git/pre-push";
const TRUSTED_SCRIPT: &str = "#!/usr/bin/env python3\nraise SystemExit(0)\n";
const PYTHON_PROBE_ENV: &str = "NGG_PYTHON_PROBE";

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
    fixture.local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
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
    install_pre_push_hook(
        &fixture.local,
        "#!/bin/sh\ncat > \"$PWD/hook-input\"\nprintf '%s\\n' \"$1\" \"$2\" > \"$PWD/hook-args\"\n",
    );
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
    let root = fixture.local.workdir().unwrap();
    let hooks = root.join(".local-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let installed = install_pre_push_hook(&fixture.local, "#!/bin/sh\nexit 1\n");
    fs::rename(installed, hooks.join("pre-push")).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", ".local-hooks").unwrap();
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn substituted_hooks_path_is_refused_against_the_head_blob() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    track_hook(&fixture, TRUSTED_SCRIPT);
    install_pre_push_hook(&fixture.local, TRUSTED_SCRIPT);
    let root = fixture.local.workdir().unwrap();
    let replacement = root.join("substituted-hooks");
    fs::create_dir_all(&replacement).unwrap();
    let installed = install_pre_push_hook(&fixture.local, "#!/bin/sh\nexit 0\n");
    fs::rename(installed, replacement.join("pre-push")).unwrap();
    fixture
        .local
        .config()
        .unwrap()
        .set_str("core.hooksPath", replacement.to_str().unwrap())
        .unwrap();
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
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
    install_pre_push_hook(&fixture.local, TRUSTED_SCRIPT);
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
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let result = push_branch(repo_path(&fixture), &request(TOPIC, false), &NoCredentials);
    std::env::set_var("PATH", original_path);
    assert!(!marker.exists());
    match result {
        Ok(_) => assert_eq!(
            fixture.remote.refname_to_id(TOPIC_REF).unwrap(),
            fixture.local.refname_to_id(TOPIC_REF).unwrap()
        ),
        Err(error) => {
            assert!(matches!(error, Error::Validation { reason } if reason.contains("pre-push")));
            assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
        }
    }
}

#[test]
fn missing_hook_refuses_without_moving_the_remote_ref() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    fs::remove_file(fixture.local.path().join("hooks/pre-push")).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn failing_hook_refuses_without_moving_the_remote_ref() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    install_pre_push_hook(&fixture.local, "#!/bin/sh\nexit 1\n");
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn non_executable_hook_refuses_without_moving_the_remote_ref() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_with_topic(true, CODE_FILE);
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
