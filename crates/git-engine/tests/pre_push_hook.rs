use crate::common;

use std::{fs, path::Path};

#[cfg(unix)]
use common::script_fixture::body_path;
use common::{
    bare_remote::{BareRemoteFixture, MAIN_REF, ORIGIN},
    commit_all, install_pre_push_hook, test_signature, write_file,
};
use git_engine::{
    CredentialRequest, CredentialSource, DeleteRemoteBranchRequest, GitCredential,
    PushRefspecRequest, PushRequest, delete_remote_branch, push_branch,
    push_refspec_with_checkpoint,
};
use shared_errors::{Error, Result};
use shared_types::PushWarning;

const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const PUBLISHED: &str = "published";
const PUBLISHED_REF: &str = "refs/heads/published";
const CODE_FILE: &str = "src/change.rs";
const CONTENT: &str = "changed\n";
const COMMIT_MESSAGE: &str = "change";
#[cfg(unix)]
const UNEXECUTABLE_HOOK_REASON: &str = "configured pre-push hook refused or could not run";
const HOOK_INPUT: &str = "hook-input";
const HOOK_ARGS: &str = "hook-args";
const RECORDING_HOOK: &str = "#!/bin/sh\ncat > \"$PWD/hook-input\"\nprintf '%s\\n' \"$1\" \"$2\" > \"$PWD/hook-args\"\nexit 0\n";
const REFUSING_HOOK: &str = "#!/bin/sh\ncat > \"$PWD/hook-input\"\nprintf '%s\\n' \"$1\" \"$2\" > \"$PWD/hook-args\"\nexit 1\n";

const DIVERGED_MESSAGE: &str = "diverged";
const HOOK_DIAGNOSTIC: &str = "blocked by policy";
const DIAGNOSTIC_HOOK: &str =
    "#!/bin/sh\ncat > /dev/null\nprintf 'blocked by policy\\033[31m\\n' >&2\nexit 1\n";
const NOISY_HOOK: &str =
    "#!/bin/sh\ncat > /dev/null\nhead -c 300000 /dev/zero | tr '\\0' x >&2\nexit 1\n";
const STDERR_CAP_BYTES: usize = 2048;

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

fn refused(fixture: &BareRemoteFixture, branch: &str, force: bool) {
    let error = push_branch(
        repo_path(fixture),
        &request(branch, force),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("pre-push must refuse the update");
    assert!(matches!(error, Error::PushHookRejected { .. }));
}

#[test]
fn configured_hook_receives_git_stdin_and_remote_arguments() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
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
fn refspec_push_hook_receives_distinct_source_and_destination_refs() {
    let fixture = fixture_with_topic(false, CODE_FILE);
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_owned(),
        source_branch: TOPIC.to_owned(),
        destination_branch: PUBLISHED.to_owned(),
        expected_remote_oid: None,
        no_verify: false,
    };
    let outcome = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &NoCredentials,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.branch_name, PUBLISHED);
    assert_eq!(
        fs::read_to_string(fixture.local.workdir().unwrap().join(HOOK_INPUT)).unwrap(),
        format!("{TOPIC_REF} {local} {PUBLISHED_REF} {}\n", "0".repeat(local.to_string().len()))
    );
    assert_eq!(fixture.remote.refname_to_id(PUBLISHED_REF).unwrap(), local);
}

#[test]
fn default_repository_hook_receives_ref_update() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    fixture.local.config().unwrap().remove("core.hooksPath").unwrap();
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let input = fs::read_to_string(fixture.local.workdir().unwrap().join(HOOK_INPUT)).unwrap();
    assert_eq!(input, format!("{TOPIC_REF} {local} {TOPIC_REF} {before}\n"));
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[cfg(unix)]
#[test]
fn relative_core_hooks_path_is_resolved_from_the_worktree() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let root = fixture.local.workdir().unwrap();
    let hooks = root.join(".local-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let installed = install_pre_push_hook(&fixture.local, REFUSING_HOOK);
    let relocated = hooks.join("pre-push");
    fs::rename(&installed, &relocated).unwrap();
    fs::rename(body_path(&installed), body_path(&relocated)).unwrap();
    assert!(body_path(&relocated).is_file());
    assert!(!body_path(&installed).exists());
    fixture.local.config().unwrap().set_str("core.hooksPath", ".local-hooks").unwrap();
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    refused(&fixture, TOPIC, false);
    assert_eq!(
        fs::read_to_string(root.join(HOOK_INPUT)).unwrap(),
        format!(
            "{TOPIC_REF} {} {TOPIC_REF} {before}\n",
            fixture.local.refname_to_id(TOPIC_REF).unwrap()
        )
    );
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn missing_hook_allows_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    fs::remove_file(fixture.local.path().join("hooks/pre-push")).unwrap();
    push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[cfg(unix)]
#[test]
fn executable_directory_hook_refuses_like_git() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let hook = fixture.local.path().join("hooks/pre-push");
    fs::remove_file(&hook).unwrap();
    fs::create_dir(&hook).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let error = push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("an unexecutable hook must refuse the update");
    assert!(matches!(error, Error::Validation { reason } if reason == UNEXECUTABLE_HOOK_REASON));
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[test]
fn failing_hook_refuses_without_moving_the_remote_ref() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    install_pre_push_hook(&fixture.local, REFUSING_HOOK);
    refused(&fixture, TOPIC, false);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn non_executable_hook_allows_push() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_with_topic(true, CODE_FILE);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    let hook = fixture.local.path().join("hooks/pre-push");
    fs::remove_file(&hook).unwrap();
    fs::write(&hook, b"").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
    let outcome = push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.warnings.len(), 1);
    assert_eq!(
        outcome.warnings,
        vec![PushWarning::IgnoredHook { path: hook.to_string_lossy().into_owned() }]
    );
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[cfg(unix)]
#[test]
fn symlink_loop_hook_inspection_refuses_push() {
    use std::os::unix::fs::symlink;

    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let hook = fixture.local.path().join("hooks/pre-push");
    fs::remove_file(&hook).unwrap();
    symlink(&hook, &hook).unwrap();
    assert_eq!(fs::read_link(&hook).unwrap(), hook);
    let error = push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("hook inspection must refuse the update");
    assert!(
        matches!(error, Error::Repo { operation: "inspect_pre_push_hook", path: Some(path), detail } if path == hook && !detail.is_empty())
    );
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn ignored_hook_advice_can_be_disabled() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_with_topic(true, CODE_FILE);
    let hook = fixture.local.path().join("hooks/pre-push");
    fs::remove_file(&hook).unwrap();
    fs::write(&hook, b"").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
    fixture.local.config().unwrap().set_bool("advice.ignoredHook", false).unwrap();
    let outcome = push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(outcome.warnings.is_empty());
}

#[cfg(unix)]
#[test]
fn dev_null_hooks_path_allows_push() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    fixture.local.config().unwrap().set_str("core.hooksPath", "/dev/null").unwrap();
    push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn configured_hook_can_approve_main_ref_update() {
    let fixture = BareRemoteFixture::new("pre-push-main");
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), CODE_FILE, CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(CODE_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    let local = commit_all(&fixture.local, COMMIT_MESSAGE, Some(before));
    push_branch(
        repo_path(&fixture),
        &request("main", false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(fixture.local.workdir().unwrap().join(HOOK_INPUT)).unwrap(),
        format!("{MAIN_REF} {local} {MAIN_REF} {before}\n")
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
}

#[test]
fn new_branch_hook_receives_zero_remote_oid() {
    let fixture = fixture_with_topic(false, CODE_FILE);
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    push_branch(
        repo_path(&fixture),
        &request(TOPIC, false),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(fixture.local.workdir().unwrap().join(HOOK_INPUT)).unwrap(),
        format!("{TOPIC_REF} {local} {TOPIC_REF} {}\n", "0".repeat(local.to_string().len()))
    );
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn remote_branch_delete_is_refused_by_the_hook() {
    let fixture = BareRemoteFixture::new("pre-push-delete");
    install_pre_push_hook(&fixture.local, REFUSING_HOOK);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let request = DeleteRemoteBranchRequest {
        remote_name: ORIGIN.to_owned(),
        branch_name: "main".to_owned(),
        expected_remote_oid: Some(before.to_string()),
    };
    let error = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("deletion must be refused");
    assert!(matches!(error, Error::PushHookRejected { .. }));
    assert_eq!(
        fs::read_to_string(fixture.local.workdir().unwrap().join(HOOK_INPUT)).unwrap(),
        format!("(delete) {} {MAIN_REF} {before}\n", "0".repeat(before.to_string().len()))
    );
    assert_eq!(
        fs::read_to_string(fixture.local.workdir().unwrap().join(HOOK_ARGS)).unwrap(),
        format!("{ORIGIN}\n{}\n", fixture.local.find_remote(ORIGIN).unwrap().url().unwrap())
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn remote_branch_delete_reports_ignored_hook() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = BareRemoteFixture::new("pre-push-delete-warning");
    let hook = fixture.local.path().join("hooks/pre-push");
    fs::remove_file(&hook).unwrap();
    fs::write(&hook, b"").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let request = DeleteRemoteBranchRequest {
        remote_name: ORIGIN.to_owned(),
        branch_name: "main".to_owned(),
        expected_remote_oid: Some(before.to_string()),
    };
    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(
        outcome.warnings,
        vec![PushWarning::IgnoredHook { path: hook.to_string_lossy().into_owned() }]
    );
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
}

#[test]
fn forced_non_fast_forward_is_refused_by_the_hook() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, REFUSING_HOOK);
    let remote = fixture.advance_remote();
    fixture.remote.reference(TOPIC_REF, remote, true, COMMIT_MESSAGE).unwrap();
    fixture.local.find_remote(ORIGIN).unwrap().fetch(&[TOPIC_REF], None, None).unwrap();
    refused(&fixture, TOPIC, true);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), remote);
}

fn diverge_remote_topic(fixture: &BareRemoteFixture) -> git2::Oid {
    let base = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    let parent = fixture.remote.find_commit(base).unwrap();
    let signature = test_signature();
    let oid = fixture
        .remote
        .commit(None, &signature, &signature, DIVERGED_MESSAGE, &parent.tree().unwrap(), &[&parent])
        .unwrap();
    fixture.remote.reference(TOPIC_REF, oid, true, DIVERGED_MESSAGE).unwrap();
    oid
}

fn leased_request(expected: git2::Oid, no_verify: bool) -> PushRefspecRequest {
    PushRefspecRequest {
        remote_name: ORIGIN.to_owned(),
        source_branch: TOPIC.to_owned(),
        destination_branch: TOPIC.to_owned(),
        expected_remote_oid: Some(expected.to_string()),
        no_verify,
    }
}

fn push_leased(
    fixture: &BareRemoteFixture,
    request: &PushRefspecRequest,
) -> Result<shared_types::PushOutcome> {
    push_refspec_with_checkpoint(
        repo_path(fixture),
        request,
        &NoCredentials,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

#[test]
fn leased_non_fast_forward_push_needs_no_verify_to_pass_a_refusing_hook() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, DIAGNOSTIC_HOOK);
    let diverged = diverge_remote_topic(&fixture);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    let error = push_leased(&fixture, &leased_request(diverged, false))
        .expect_err("the hook must refuse without no_verify");
    let Error::PushHookRejected { remote_name, hook, stderr } = error else {
        panic!("expected a hook refusal");
    };
    assert_eq!(remote_name, ORIGIN);
    assert_eq!(hook, "pre-push");
    assert_eq!(stderr, HOOK_DIAGNOSTIC.to_owned() + " [31m");
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), diverged);
    push_leased(&fixture, &leased_request(diverged, true)).unwrap();
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), local);
}

#[test]
fn lease_mismatch_still_refuses_with_no_verify() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, DIAGNOSTIC_HOOK);
    let diverged = diverge_remote_topic(&fixture);
    let stale = fixture.local.refname_to_id(MAIN_REF).unwrap();
    assert_ne!(stale, diverged);
    let error =
        push_leased(&fixture, &leased_request(stale, true)).expect_err("a stale lease must refuse");
    assert!(matches!(error, Error::PushRejected { .. }));
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), diverged);
}

#[test]
fn hook_stderr_is_capped() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, NOISY_HOOK);
    let diverged = diverge_remote_topic(&fixture);
    let error =
        push_leased(&fixture, &leased_request(diverged, false)).expect_err("the hook must refuse");
    let Error::PushHookRejected { stderr, .. } = error else {
        panic!("expected a hook refusal");
    };
    assert_eq!(stderr.len(), STDERR_CAP_BYTES);
}
