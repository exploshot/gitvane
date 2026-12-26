use crate::common;

use std::fs;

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

const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const PUBLISHED: &str = "published";
const PUBLISHED_REF: &str = "refs/heads/published";
const CODE_FILE: &str = "src/change.rs";
const CONTENT: &str = "changed\n";
const COMMIT_MESSAGE: &str = "change";
const HOOK_INPUT: &str = "hook-input";
const HOOK_ARGS: &str = "hook-args";
const RECORDING_HOOK: &str = "#!/bin/sh\ncat > \"$PWD/hook-input\"\nprintf '%s\\n' \"$1\" \"$2\" > \"$PWD/hook-args\"\nexit 0\n";
const REFUSING_HOOK: &str = "#!/bin/sh\ncat > \"$PWD/hook-input\"\nprintf '%s\\n' \"$1\" \"$2\" > \"$PWD/hook-args\"\nexit 1\n";

const DIVERGED_MESSAGE: &str = "diverged";
const DIAGNOSTIC_HOOK: &str =
    "#!/bin/sh\ncat > /dev/null\nprintf 'blocked by policy\\033[31m\\n' >&2\nexit 1\n";

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::Validation { reason: "unexpected credential request".to_owned() })
    }
}

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn request(branch: &str) -> PushRequest {
    PushRequest {
        remote_name: ORIGIN.to_owned(),
        branch_name: branch.to_owned(),
        lfs_allowed: Vec::new(),
    }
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
    test_support::stage(&fixture.local, file);

    commit_all(&fixture.local, COMMIT_MESSAGE, Some(base));
    fixture
}

fn refused(fixture: &BareRemoteFixture, branch: &str) {
    let error = push_branch(
        repo_path(fixture),
        &request(branch),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("pre-push must refuse the update");
    assert!(matches!(error, Error::PushHookRejected { .. }));
}

#[test]
fn refspec_push_hook_receives_distinct_source_and_destination_refs() {
    let fixture = fixture_with_topic(false, CODE_FILE);
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    let local = fixture.local.refname_to_id(TOPIC_REF).unwrap();
    let request = PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_owned(),
        source_branch: TOPIC.to_owned(),
        destination_branch: PUBLISHED.to_owned(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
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
    refused(&fixture, TOPIC);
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
fn failing_hook_refuses_without_moving_the_remote_ref() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    install_pre_push_hook(&fixture.local, REFUSING_HOOK);
    refused(&fixture, TOPIC);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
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
        expected_local_oid: None,
        remote_name: ORIGIN.to_owned(),
        source_branch: TOPIC.to_owned(),
        destination_branch: TOPIC.to_owned(),
        expected_remote_oid: Some(expected.to_string()),
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify,
        lfs_allowed: Vec::new(),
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
fn lease_mismatch_still_refuses_with_no_verify() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    install_pre_push_hook(&fixture.local, DIAGNOSTIC_HOOK);
    let diverged = diverge_remote_topic(&fixture);
    let stale = fixture.local.refname_to_id(MAIN_REF).unwrap();
    assert_ne!(stale, diverged);
    let error =
        push_leased(&fixture, &leased_request(stale, true)).expect_err("a stale lease must refuse");
    assert!(matches!(error, Error::PushOverwriteRefused { .. }));
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), diverged);
}

// see NGG-4248
#[test]
fn configured_pre_push_hooks_all_read_the_refs_and_can_refuse() {
    let fixture = fixture_with_topic(true, CODE_FILE);
    let before = fixture.remote.refname_to_id(TOPIC_REF).unwrap();
    install_pre_push_hook(&fixture.local, RECORDING_HOOK);
    let mut config = fixture.local.config().unwrap();
    config.set_str("hook.first.event", "pre-push").unwrap();
    config.set_str("hook.first.command", "cat > first-input; exit 1; :").unwrap();
    refused(&fixture, TOPIC);
    assert_eq!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
    let root = fixture.local.workdir().unwrap();
    let expected = format!(
        "{TOPIC_REF} {} {TOPIC_REF} {before}\n",
        fixture.local.refname_to_id(TOPIC_REF).unwrap()
    );
    for file in ["first-input", HOOK_INPUT] {
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), expected, "{file}");
    }
    config.set_bool("hook.first.enabled", false).unwrap();
    push_branch(
        repo_path(&fixture),
        &request(TOPIC),
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_ne!(fixture.remote.refname_to_id(TOPIC_REF).unwrap(), before);
}
