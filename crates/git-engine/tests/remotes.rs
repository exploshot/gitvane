use crate::common;

use std::{
    fs,
    io::Write,
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use common::{
    bare_remote::{
        BareRemoteFixture, FETCH_REFSPEC, LOCAL_CONTENT, LOCAL_MESSAGE, MAIN_BRANCH, MAIN_REF,
        ORIGIN, TRACKED_FILE, TRACKING_REF,
    },
    commit_all, install_pre_push_hook, test_signature, write_file,
};
use git_engine::{
    CredentialRequest, CredentialSource, DeleteRemoteBranchRequest, FetchRequest, GitCredential,
    PushRefspecRequest, PushRequest, RemoteTrackingSnapshotOutcome, TransportCheckpointPhase,
    capture_remote_tracking_snapshot, delete_remote_branch, delete_remote_branch_with_checkpoint,
    fetch_remote, fetch_remote_with_checkpoint, list_remote_push_urls, list_remotes, push_branch,
    push_branch_with_checkpoint, push_refspec_with_checkpoint,
};
#[cfg(unix)]
use git_engine::{list_remotes_pinned, repository_metadata, with_repository_binding};
use git2::{Oid, WorktreeAddOptions};
use shared_errors::{Error, Result};
use shared_types::PushWarning;

const DELETE_FIXTURE: &str = "remotes-delete";
const INVALID_EXPECTED_OID: &str = "bad";
const ALIAS_BRANCH: &str = "alias";
const ALIAS_REF: &str = "refs/heads/alias";
const ACTUAL_REF: &str = "refs/heads/actual";
const ALIAS_FETCH_REFSPEC: &str = "refs/heads/actual:refs/remotes/origin/alias";
const MAIN_ALIAS_FETCH_REFSPEC: &str = "refs/heads/main:refs/remotes/origin/alias";
const ALIAS_TRACKING_REF: &str = "refs/remotes/origin/alias";
const ORIGIN_FETCH_CONFIG_KEY: &str = "remote.origin.fetch";
const SLASH_REMOTE_NAME: &str = "origin/team";
const OVERLAPPING_BRANCH: &str = "team/main";
const OVERLAPPING_REF: &str = "refs/heads/team/main";
const FIXTURE_REFLOG: &str = "fixture remote branch";
const UNREACHABLE_REMOTE_URL: &str = "https://127.0.0.1:1/invalid.git";
const LIST_FIXTURE: &str = "remotes-list";
#[cfg(target_os = "macos")]
const PINNED_LIST_FIXTURE: &str = "remotes-pinned-list";
#[cfg(target_os = "macos")]
const PINNED_URL_REWRITE_KEY: &str = "url.https://github.com/.insteadOf";
#[cfg(target_os = "macos")]
const PINNED_URL_REWRITE_PREFIX: &str = "gh:";
#[cfg(target_os = "macos")]
const PINNED_REWRITTEN_REMOTE: &str = "gh:team/project.git";
#[cfg(target_os = "macos")]
const PINNED_INCLUDED_REMOTE: &str = "included";
#[cfg(target_os = "macos")]
const PINNED_INCLUDED_URL: &str = "https://example.test/included.git";
#[cfg(target_os = "macos")]
const PINNED_INCLUDE_FILE: &str = "included.config";
#[cfg(target_os = "macos")]
const PINNED_CONDITIONAL_PREFIX: &str = "inc:";
#[cfg(target_os = "macos")]
const PINNED_CONDITIONAL_URL: &str = "https://example.test/team/project.git";
#[cfg(target_os = "macos")]
const PINNED_CONDITIONAL_BASE: &str = "https://example.test/";
#[cfg(target_os = "macos")]
const PINNED_GLOBAL_INCLUDE_CASE: &str = "GITVANE_PINNED_GLOBAL_INCLUDE_CASE";
#[cfg(target_os = "macos")]
const PINNED_GLOBAL_REMOTE: &str = "global";
#[cfg(target_os = "macos")]
const PINNED_GLOBAL_REMOTE_URL: &str = "https://example.test/global.git";
#[cfg(target_os = "macos")]
const PINNED_BRANCH_REMOTE: &str = "branch";
#[cfg(target_os = "macos")]
const PINNED_BRANCH_REMOTE_URL: &str = "https://example.test/branch.git";
#[cfg(target_os = "macos")]
const PINNED_BRANCH_INCLUDE_FILE: &str = "branch.config";
#[cfg(target_os = "macos")]
const PINNED_PUSH_ONLY_REMOTE: &str = "pushonly";
#[cfg(target_os = "macos")]
const PINNED_PUSH_ONLY_URL: &str = "https://example.test/push-only.git";
const LINKED_REMOTE_WORKTREE: &str = "linked-remotes";
const GITLAB_REMOTE: &str = "gitlab";
const SSH_REMOTE: &str = "ssh";
const SCP_REMOTE: &str = "scp";
const PROVIDER_REMOTE_CASES: [(&str, &str, &str); 4] = [
    (
        ORIGIN,
        "https://github.com/exploshot/next-git-gui.git",
        "https://github.com/exploshot/next-git-gui.git",
    ),
    (
        GITLAB_REMOTE,
        "gitlab.com:exploshot/next-git-gui.git",
        "gitlab.com:exploshot/next-git-gui.git",
    ),
    (
        SSH_REMOTE,
        "ssh://git@github.com/exploshot/next-git-gui.git",
        "ssh://github.com/exploshot/next-git-gui.git",
    ),
    (
        SCP_REMOTE,
        "git@gitlab.com:exploshot/next-git-gui.git",
        "gitlab.com:exploshot/next-git-gui.git",
    ),
];
const FETCH_FIXTURE: &str = "remotes-fetch";
const PUSH_FIXTURE: &str = "remotes-push";
const REFUSAL_FIXTURE: &str = "remotes-refusal";
const FORCE_FIXTURE: &str = "remotes-force";
const VALIDATION_FIXTURE: &str = "remotes-validation";
const EXPECTED_REMOTE_COUNT: usize = 1;
const EXPECTED_FETCH_UPDATE_COUNT: usize = 1;
const NO_CREDENTIAL_REQUESTS: usize = 0;
const ONE_COMPLETED_AUTHENTICATION: usize = 1;
const INVALID_REMOTE_NAME: &str = "origin/../evil";
const INVALID_BRANCH_NAME: &str = "bad..name";
const INVALID_REFSPEC: &str = "refs/heads/main:refs/remotes/origin/ma in";
const UNKNOWN_BRANCH: &str = "missing-branch";
const DISTINCT_VALIDATION_RULES: usize = 4;
const SANITIZE_FIXTURE: &str = "remotes-sanitize";
const USERINFO_FIXTURE: &str = "remotes-userinfo";
const FETCH_DESTINATION_FIXTURE: &str = "remotes-fetch-destination";
const UPSTREAM: &str = "upstream";
const AMBIGUOUS_REMOTE: &str = "ambiguous";
const AMBIGUOUS_REMOTE_FETCH_KEY: &str = "remote.ambiguous.fetch";
const REMOTE_USERNAME: &str = "s3cretuser";
const REMOTE_TOKEN: &str = "t0kenvalue";
const USERINFO_REMOTE_URL: &str = "https://s3cretuser:t0kenvalue@example.test/org/repo.git";
const SANITIZED_REMOTE_URL: &str = "https://example.test/org/repo.git";
const UNRESOLVABLE_FILE_URL: &str = "file://s3cretuser:t0kenvalue@example.test/org/repo.git";
const SANITIZED_FILE_URL: &str = "file://example.test/org/repo.git";
const LOCAL_DESTINATION_REFSPEC: &str = "+refs/heads/*:refs/heads/*";
const URL_CONFIG_KEY: &str = "remote.upstream.url";
const FETCH_CONFIG_KEY: &str = "remote.upstream.fetch";
const FIND_LOCAL_BRANCH_OPERATION: &str = "find_local_branch";
const CHECKPOINT_REFUSAL: &str = "lease fence rejected transport publication";
const CHECKPOINT_HOOK_MARKER: &str = "checkpoint-hook-marker";
const NON_TRACKING_REFERENCE: &str = "refs/heads/main";
const PUSH_URL_FIXTURE: &str = "remotes-push-url-list";
const PUSH_URL_REMOTE_COUNT: usize = 2;
const PUSH_URL_CONFIG_KEY: &str = "remote.origin.pushurl";
const PUSH_URL_WITH_USERINFO: &str = "https://push-user:push-token@example.test/org/push.git";
const SANITIZED_PUSH_URL: &str = "https://example.test/org/push.git";
const AMBIGUOUS_SOURCE_FIXTURE: &str = "remotes-ambiguous-source";
const LONG_SOURCE_FIXTURE: &str = "remotes-long-source";
const TOO_LONG_SOURCE_LENGTH: usize = 256;
const AMBIGUOUS_PUSH_SOURCE: &str = "push source names both a local branch and a tag";
const PUSH_TAG_ALREADY_EXISTS: &str = "already exists";
const LIGHTWEIGHT_TAG_FIXTURE: &str = "remotes-tag-lightweight";
const ANNOTATED_TAG_FIXTURE: &str = "remotes-tag-annotated";
const TAG_NOOP_FIXTURE: &str = "remotes-tag-noop";
const LIGHTWEIGHT_TAG_NAME: &str = "v1";
const ANNOTATED_TAG_NAME: &str = "v2";
const ANNOTATED_TAG_MESSAGE: &str = "release";
const CALLER_FETCH_CASE: &str = "GITVANE_CALLER_FETCH_CASE";
const CALLER_REFSPEC: &str = "+refs/heads/side:refs/remotes/origin/side";
const CALLER_TRACKING: &str = "refs/remotes/origin/side";
const CALLER_SIDE: &str = "refs/heads/side";
const FETCH_CONFIG_REPETITIONS: usize = 8_000;
const FETCH_CONFIG_OUTPUT_LIMIT_BYTES: usize = 256 * 1024;

#[test]
fn caller_fetch_refspecs_reject_oversized_config_output() {
    let fixture = BareRemoteFixture::new("caller-fetch-output-limit");
    let config_path = fixture.local.path().join("config");
    let repeated = format!("\tfetch = {FETCH_REFSPEC}\n").repeat(FETCH_CONFIG_REPETITIONS);
    assert!(repeated.len() > FETCH_CONFIG_OUTPUT_LIMIT_BYTES);
    let mut config = fs::OpenOptions::new().append(true).open(config_path).unwrap();
    config.write_all(format!("\n[remote \"{ORIGIN}\"]\n{repeated}").as_bytes()).unwrap();

    let error = git_engine::configured_fetch_refspecs(
        repo_path(&fixture),
        ORIGIN,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::OutputLimitExceeded {
            operation: "read_fetch_config",
            limit: FETCH_CONFIG_OUTPUT_LIMIT_BYTES,
        }
    ));
}

#[test]
fn caller_no_tags_matches_stock_git() {
    const TEST: &str = "caller_no_tags_matches_stock_git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("remote.origin.tagOpt", "--no-tags".into())]);
        return;
    }
    assert_caller_tag_policy_matches_stock_git("caller-no-tags", false);
}

#[test]
fn caller_all_tags_matches_stock_git() {
    const TEST: &str = "caller_all_tags_matches_stock_git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("remote.origin.tagOpt", "--tags".into())]);
        return;
    }
    assert_caller_tag_policy_matches_stock_git("caller-all-tags", true);
}

fn assert_caller_tag_policy_matches_stock_git(name: &str, expected_tag: bool) {
    const TAG_REF: &str = "refs/tags/caller-release";
    const TAG_NAME: &str = "caller-release";
    const TAG_MESSAGE: &str = "release";
    let fixture = BareRemoteFixture::new(name);
    let stock_path = fixture.root().join("stock-tags");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let advanced = fixture.advance_remote();
    let tagged_oid = if expected_tag {
        let tree = fixture.remote.find_commit(advanced).unwrap().tree().unwrap();
        fixture
            .remote
            .commit(None, &test_signature(), &test_signature(), TAG_MESSAGE, &tree, &[])
            .unwrap()
    } else {
        advanced
    };
    let object = fixture.remote.find_object(tagged_oid, None).unwrap();
    fixture.remote.tag(TAG_NAME, &object, &test_signature(), TAG_MESSAGE, false).unwrap();
    let stock_output =
        Command::new("git").arg("-C").arg(&stock_path).args(["fetch", ORIGIN]).output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let refspecs = git_engine::configured_fetch_refspecs(
        repo_path(&fixture),
        ORIGIN,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    fetch_remote(
        repo_path(&fixture),
        &FetchRequest { refspecs, download_tags: true, ..fetch_request() },
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(stock.find_reference(TAG_REF).is_ok(), expected_tag);
    assert_eq!(fixture.local.find_reference(TAG_REF).is_ok(), expected_tag);
}

#[test]
fn caller_only_remote_pushes_like_stock_git() {
    const TEST: &str = "caller_only_remote_pushes_like_stock_git";
    const CALLER: &str = "caller";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("remote.caller.url", "placeholder".into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-only-push");
    let target_path = fixture.root().join("caller-push.git");
    let target = git2::Repository::init_bare(&target_path).unwrap();
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", &target_path) };
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(repo_path(&fixture))
        .args(["push", CALLER, "main:main"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let pushed = push_branch(
        repo_path(&fixture),
        &PushRequest { remote_name: CALLER.into(), branch_name: MAIN_BRANCH.into(), force: false },
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(pushed.local_oid, target.refname_to_id(MAIN_REF).unwrap().to_string());
}

#[test]
fn caller_only_remote_deletion_matches_stock_git() {
    const TEST: &str = "caller_only_remote_deletion_matches_stock_git";
    const CALLER: &str = "caller";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("remote.caller.url", "placeholder".into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-only-delete");
    let stock_path = fixture.root().join("stock-delete.git");
    let stock = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.remote.path().to_str().unwrap(), &stock_path)
        .unwrap();
    let oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", &stock_path) };
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(repo_path(&fixture))
        .args(["push", CALLER, ":refs/heads/main"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert!(stock.find_reference(MAIN_REF).is_err());
    stock.reference(MAIN_REF, oid, true, FIXTURE_REFLOG).unwrap();
    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &DeleteRemoteBranchRequest {
            remote_name: CALLER.into(),
            branch_name: MAIN_BRANCH.into(),
            expected_remote_oid: Some(oid.to_string()),
        },
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(outcome.deleted_remote_oid, oid.to_string());
    assert!(stock.find_reference(MAIN_REF).is_err());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), oid);
}

#[test]
fn caller_fetch_mapping_does_not_redirect_remote_deletion() {
    const TEST: &str = "caller_fetch_mapping_does_not_redirect_remote_deletion";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[(ORIGIN_FETCH_CONFIG_KEY, ALIAS_FETCH_REFSPEC.into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-delete-mapping");
    let stock_path = fixture.root().join("stock-delete-mapping.git");
    let stock = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.remote.path().to_str().unwrap(), &stock_path)
        .unwrap();
    let oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    unsafe { std::env::set_var("GIT_CONFIG_COUNT", "2") };
    unsafe { std::env::set_var("GIT_CONFIG_KEY_1", PUSH_URL_CONFIG_KEY) };
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_1", &stock_path) };
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(repo_path(&fixture))
        .args(["push", ORIGIN, ":refs/heads/main"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert!(stock.find_reference(MAIN_REF).is_err());
    stock.reference(MAIN_REF, oid, true, FIXTURE_REFLOG).unwrap();
    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &delete_request(&fixture),
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(outcome.deleted_remote_oid, oid.to_string());
    assert!(stock.find_reference(MAIN_REF).is_err());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), oid);
}

#[test]
fn caller_push_credential_identity_uses_overridden_url() {
    const TEST: &str = "caller_push_credential_identity_uses_overridden_url";
    const URL: &str = "https://caller.example.invalid/repository.git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("remote.origin.pushurl", URL.into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-credential-url");
    let identity = git_engine::configured_remote_credential_identity(
        repo_path(&fixture),
        ORIGIN,
        git_engine::RemoteIntent::Push,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap()
    .unwrap();
    let expected = git_engine::remote_credential_identity(URL).unwrap().unwrap();
    assert_eq!(identity, expected);
}

fn caller_fetch_child(test: &str, values: &[(&str, String)]) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test, "--nocapture"]);
    command.env(CALLER_FETCH_CASE, test);
    command.env("GIT_CONFIG_COUNT", values.len().to_string());
    for (index, (key, value)) in values.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{index}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn caller_fetch_refspec_matches_stock_git() {
    const TEST: &str = "caller_fetch_refspec_matches_stock_git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[(ORIGIN_FETCH_CONFIG_KEY, CALLER_REFSPEC.into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-fetch-refspec");
    let stock_path = fixture.root().join("stock-refspec");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference(CALLER_SIDE, oid, true, "fixture").unwrap();
    let stock_output =
        Command::new("git").arg("-C").arg(&stock_path).args(["fetch", ORIGIN]).output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let refspecs = git_engine::configured_fetch_refspecs(
        repo_path(&fixture),
        ORIGIN,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert!(refspecs.iter().any(|value| value == CALLER_REFSPEC));
    let request = FetchRequest { refspecs, ..fetch_request() };
    fetch_remote(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(
        fixture.local.refname_to_id(CALLER_TRACKING).unwrap(),
        stock.refname_to_id(CALLER_TRACKING).unwrap()
    );
}

#[test]
fn caller_only_remote_fetches_like_stock_git() {
    const TEST: &str = "caller_only_remote_fetches_like_stock_git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(
            TEST,
            &[
                ("remote.caller.url", "placeholder".into()),
                ("remote.caller.fetch", "+refs/heads/main:refs/remotes/caller/main".into()),
            ],
        );
        return;
    }
    let fixture = BareRemoteFixture::new("caller-only-remote");
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", fixture.remote.path()) };
    let stock_path = fixture.root().join("stock-caller-only");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let stock_output =
        Command::new("git").arg("-C").arg(&stock_path).args(["fetch", "caller"]).output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let refspecs = git_engine::configured_fetch_refspecs(
        repo_path(&fixture),
        "caller",
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    let request =
        FetchRequest { remote_name: "caller".into(), refspecs, prune: false, download_tags: false };
    fetch_remote(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(
        fixture.local.refname_to_id("refs/remotes/caller/main").unwrap(),
        stock.refname_to_id("refs/remotes/caller/main").unwrap()
    );
}

#[test]
fn caller_fetch_prune_matches_stock_git() {
    const TEST: &str = "caller_fetch_prune_matches_stock_git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("fetch.prune", "true".into())]);
        return;
    }
    assert_prune_matches_stock_git("caller-fetch-prune");
}

#[test]
fn caller_remote_prune_matches_stock_git() {
    const TEST: &str = "caller_remote_prune_matches_stock_git";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(TEST, &[("remote.origin.prune", "true".into())]);
        return;
    }
    assert_prune_matches_stock_git("caller-remote-prune");
}

fn assert_prune_matches_stock_git(name: &str) {
    let fixture = BareRemoteFixture::new(name);
    let stock_path = fixture.root().join("stock-prune");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference(CALLER_SIDE, oid, true, "fixture").unwrap();
    for repo in [&fixture.local, &stock] {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo.workdir().unwrap())
            .args(["fetch", ORIGIN])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(repo.find_reference(CALLER_TRACKING).is_ok());
    }
    fixture.remote.find_reference(CALLER_SIDE).unwrap().delete().unwrap();
    let stock_output =
        Command::new("git").arg("-C").arg(&stock_path).args(["fetch", ORIGIN]).output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let refspecs = git_engine::configured_fetch_refspecs(
        repo_path(&fixture),
        ORIGIN,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    let request = FetchRequest { refspecs, ..fetch_request() };
    fetch_remote(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(
        fixture.local.find_reference(CALLER_TRACKING).is_ok(),
        stock.find_reference(CALLER_TRACKING).is_ok()
    );
}

#[derive(Default)]
struct CountingCredentialSource {
    requests: AtomicUsize,
    authenticated: AtomicUsize,
}

impl CredentialSource for CountingCredentialSource {
    fn authenticated(&self) {
        self.authenticated.fetch_add(1, Ordering::SeqCst);
    }

    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

impl CountingCredentialSource {
    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    fn authenticated(&self) -> usize {
        self.authenticated.load(Ordering::SeqCst)
    }
}

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn advance_local(fixture: &BareRemoteFixture) -> Oid {
    let parent = fixture.local.head().unwrap().target().unwrap();
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, LOCAL_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, LOCAL_MESSAGE, Some(parent))
}

fn configure_upstream(fixture: &BareRemoteFixture, url: &str) {
    let mut config = fixture.local.config().unwrap();
    config.set_str(URL_CONFIG_KEY, url).unwrap();
    config.set_str(FETCH_CONFIG_KEY, FETCH_REFSPEC).unwrap();
}

fn fetch_request() -> FetchRequest {
    FetchRequest {
        remote_name: ORIGIN.to_string(),
        refspecs: vec![FETCH_REFSPEC.to_string()],
        prune: false,
        download_tags: false,
    }
}

fn push_request(force: bool) -> PushRequest {
    PushRequest { remote_name: ORIGIN.to_string(), branch_name: MAIN_BRANCH.to_string(), force }
}

#[test]
fn refspec_push_resolves_a_raw_commit_oid() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let local = advance_local(&fixture);
    let source = CountingCredentialSource::default();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: local.to_string(),
        destination_branch: ALIAS_BRANCH.to_string(),
        expected_remote_oid: None,
    };

    let outcome = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(outcome.branch_name, ALIAS_BRANCH);
    assert_eq!(outcome.local_oid, local.to_string());
    assert_eq!(fixture.remote.refname_to_id(ALIAS_REF).unwrap(), local);
}

#[test]
fn refspec_push_refuses_a_non_fast_forward_destination() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let (local, remote) = fixture.diverge();
    let source = CountingCredentialSource::default();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
    };

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::PushNonFastForward { .. }));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
    assert_ne!(local, remote);
}

#[test]
fn refspec_push_refuses_an_empty_source() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let source = CountingCredentialSource::default();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: String::new(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
    };

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn list_remotes_reports_the_configured_origin() {
    let fixture = BareRemoteFixture::new(LIST_FIXTURE);
    let entries = list_remotes(repo_path(&fixture)).unwrap();
    assert_eq!(entries.len(), EXPECTED_REMOTE_COUNT);
    let origin = entries.first().expect("origin entry");
    assert_eq!(origin.name, ORIGIN);
    assert_eq!(
        std::fs::canonicalize(&origin.sanitized_url).unwrap(),
        fixture.remote.path().canonicalize().unwrap()
    );

    fixture.local.remote_set_url(ORIGIN, PROVIDER_REMOTE_CASES[0].1).unwrap();
    for (name, url, _) in PROVIDER_REMOTE_CASES.iter().skip(1) {
        fixture.local.remote(name, url).unwrap();
    }
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.local.branch(LINKED_REMOTE_WORKTREE, &head, false).unwrap();
    let linked_path = fixture.root().join(LINKED_REMOTE_WORKTREE);
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.local.worktree(LINKED_REMOTE_WORKTREE, &linked_path, Some(&options)).unwrap();

    for path in [fixture.local.workdir().unwrap(), linked_path.as_path()] {
        let entries = list_remotes(path.to_str().unwrap()).unwrap();
        assert!(!entries.is_empty());
        assert_eq!(entries.len(), PROVIDER_REMOTE_CASES.len());
        for (name, _, sanitized_url) in PROVIDER_REMOTE_CASES {
            let entry = entries.iter().find(|entry| entry.name == name).unwrap();
            assert_eq!(entry.sanitized_url, sanitized_url);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_list_remotes_matches_linked_worktree_and_url_rewrite() {
    let fixture = BareRemoteFixture::new(PINNED_LIST_FIXTURE);
    fixture
        .local
        .config()
        .unwrap()
        .set_str(PINNED_URL_REWRITE_KEY, PINNED_URL_REWRITE_PREFIX)
        .unwrap();
    fixture.local.remote_set_url(ORIGIN, PINNED_REWRITTEN_REMOTE).unwrap();
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.local.branch(LINKED_REMOTE_WORKTREE, &head, false).unwrap();
    let linked_path = fixture.root().join(LINKED_REMOTE_WORKTREE);
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.local.worktree(LINKED_REMOTE_WORKTREE, &linked_path, Some(&options)).unwrap();

    for path in [fixture.local.workdir().unwrap(), linked_path.as_path()] {
        let metadata = repository_metadata(path.to_str().unwrap()).unwrap();
        let directory = fs::File::open(path).unwrap();
        let pinned =
            with_repository_binding(path, &metadata, || list_remotes_pinned(&directory)).unwrap();
        let ordinary = list_remotes(path.to_str().unwrap()).unwrap();
        assert_eq!(pinned, ordinary);
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn pinned_list_remotes_refuses_replaced_git_directory_before_opening_it() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    repository.remote(ORIGIN, UNREACHABLE_REMOTE_URL).expect("remote");
    let metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let directory = fs::File::open(&checkout).expect("pinned checkout");
    fs::rename(checkout.join(".git"), root.path().join("original.git"))
        .expect("admitted git directory moved");
    fs::create_dir(checkout.join(".git")).expect("replacement git directory");

    let result = with_repository_binding(&checkout, &metadata, || list_remotes_pinned(&directory));
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn pinned_list_remotes_reports_unavailable_when_git_directory_vanishes() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("repository");
    let metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let directory = fs::File::open(&checkout).expect("pinned checkout");
    let gitdir = checkout.join(".git");
    fs::rename(&gitdir, root.path().join("parked.git")).expect("move Git directory");

    let result = with_repository_binding(&checkout, &metadata, || list_remotes_pinned(&directory));
    assert!(matches!(
        result,
        Err(Error::RepositoryPathUnavailable { path }) if path == gitdir
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_list_remotes_loads_relative_config_include() {
    let fixture = BareRemoteFixture::new("pinned-relative-include");
    let checkout = fixture.local.workdir().expect("checkout");
    let gitdir = fixture.local.path();
    fs::write(
        gitdir.join(PINNED_INCLUDE_FILE),
        format!("[remote \"{PINNED_INCLUDED_REMOTE}\"]\n\turl = {PINNED_INCLUDED_URL}\n"),
    )
    .expect("included config");
    let mut config =
        fs::OpenOptions::new().append(true).open(gitdir.join("config")).expect("repository config");
    config
        .write_all(format!("\n[include]\n\tpath = {PINNED_INCLUDE_FILE}\n").as_bytes())
        .expect("include directive");

    let metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let directory = fs::File::open(checkout).expect("pinned checkout");
    let remotes = with_repository_binding(checkout, &metadata, || list_remotes_pinned(&directory))
        .expect("pinned remotes");
    assert!(remotes.iter().any(|remote| {
        remote.name == PINNED_INCLUDED_REMOTE && remote.sanitized_url == PINNED_INCLUDED_URL
    }));
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_list_remotes_loads_gitdir_conditional_include_and_url_rewrite() {
    let fixture = BareRemoteFixture::new("pinned-conditional-include");
    let checkout = fixture.local.workdir().expect("checkout");
    let gitdir = fixture.local.path();
    fixture.local.remote_set_url(ORIGIN, "inc:team/project.git").expect("aliased remote");
    fs::write(
        gitdir.join(PINNED_INCLUDE_FILE),
        format!("[url \"{PINNED_CONDITIONAL_BASE}\"]\n\tinsteadOf = {PINNED_CONDITIONAL_PREFIX}\n"),
    )
    .expect("conditional config");
    let mut config =
        fs::OpenOptions::new().append(true).open(gitdir.join("config")).expect("repository config");
    config
        .write_all(
            format!(
                "\n[includeIf \"gitdir:{}\"]\n\tpath = {PINNED_INCLUDE_FILE}\n",
                gitdir.canonicalize().expect("canonical git directory").display()
            )
            .as_bytes(),
        )
        .expect("conditional directive");

    let metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let directory = fs::File::open(checkout).expect("pinned checkout");
    let remotes = with_repository_binding(checkout, &metadata, || list_remotes_pinned(&directory))
        .expect("pinned remotes");
    assert!(
        remotes.iter().any(|remote| {
            remote.name == ORIGIN && remote.sanitized_url == PINNED_CONDITIONAL_URL
        })
    );
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_list_remotes_loads_global_gitdir_conditional_include() {
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--ignored",
            "--exact",
            "remotes::pinned_global_gitdir_conditional_include_child",
            "--nocapture",
        ])
        .env(PINNED_GLOBAL_INCLUDE_CASE, "1")
        .output()
        .expect("isolated child");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "isolated child fixture configures process-global libgit2 paths"]
fn pinned_global_gitdir_conditional_include_child() {
    assert!(std::env::var_os(PINNED_GLOBAL_INCLUDE_CASE).is_some());
    let fixture = BareRemoteFixture::new("pinned-global-conditional-include");
    let checkout = fixture.local.workdir().expect("checkout");
    let gitdir = fixture.local.path();
    fixture.local.remote_set_url(ORIGIN, PINNED_REWRITTEN_REMOTE).expect("aliased remote");
    let config_root = tempfile::tempdir().expect("config directory");
    let included = config_root.path().join(PINNED_INCLUDE_FILE);
    let branch_included = config_root.path().join(PINNED_BRANCH_INCLUDE_FILE);
    fs::write(
        &included,
        format!(
            "[remote \"{PINNED_GLOBAL_REMOTE}\"]\n\turl = {PINNED_GLOBAL_REMOTE_URL}\n[url \"{PINNED_CONDITIONAL_BASE}\"]\n\tinsteadOf = {PINNED_CONDITIONAL_PREFIX}\n"
        ),
    )
    .expect("included config");
    fs::write(
        &branch_included,
        format!("[remote \"{PINNED_BRANCH_REMOTE}\"]\n\turl = {PINNED_BRANCH_REMOTE_URL}\n"),
    )
    .expect("branch config");
    fs::write(
        config_root.path().join(".gitconfig"),
        format!(
            "[includeIf \"gitdir:{}\"]\n\tpath = {}\n[includeIf \"onbranch:{MAIN_BRANCH}\"]\n\tpath = {}\n",
            gitdir.canonicalize().expect("canonical Git directory").display(),
            included.display(),
            branch_included.display()
        ),
    )
    .expect("global config");
    unsafe {
        for level in [
            git2::ConfigLevel::System,
            git2::ConfigLevel::Global,
            git2::ConfigLevel::XDG,
            git2::ConfigLevel::ProgramData,
        ] {
            git2::opts::set_search_path(level, config_root.path()).expect("config search path");
        }
    }

    let metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let directory = fs::File::open(checkout).expect("pinned checkout");
    let pinned = with_repository_binding(checkout, &metadata, || list_remotes_pinned(&directory))
        .expect("pinned remotes");
    assert!(pinned.iter().any(|remote| {
        remote.name == PINNED_GLOBAL_REMOTE && remote.sanitized_url == PINNED_GLOBAL_REMOTE_URL
    }));
    assert!(pinned.iter().any(|remote| {
        remote.name == PINNED_BRANCH_REMOTE && remote.sanitized_url == PINNED_BRANCH_REMOTE_URL
    }));
    assert!(
        pinned.iter().any(|remote| {
            remote.name == ORIGIN && remote.sanitized_url == PINNED_CONDITIONAL_URL
        })
    );
    assert_eq!(pinned, list_remotes(checkout.to_str().expect("checkout path")).expect("remotes"));
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_list_remotes_keeps_other_remotes_when_one_has_only_pushurl() {
    let fixture = BareRemoteFixture::new("pinned-pushurl-only");
    let checkout = fixture.local.workdir().expect("checkout");
    fixture
        .local
        .config()
        .expect("config")
        .set_str(&format!("remote.{PINNED_PUSH_ONLY_REMOTE}.pushurl"), PINNED_PUSH_ONLY_URL)
        .expect("pushurl only remote");
    let metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("admitted metadata");
    let directory = fs::File::open(checkout).expect("pinned checkout");
    let remotes = with_repository_binding(checkout, &metadata, || list_remotes_pinned(&directory))
        .expect("pinned remotes");
    assert_eq!(remotes.len(), EXPECTED_REMOTE_COUNT + 1);
    assert!(remotes.iter().any(|remote| remote.name == ORIGIN));
    assert!(remotes.iter().any(|remote| {
        remote.name == PINNED_PUSH_ONLY_REMOTE && remote.sanitized_url.is_empty()
    }));
    assert_eq!(remotes, list_remotes(checkout.to_str().expect("checkout path")).expect("remotes"));
}

#[test]
fn list_remote_push_urls_uses_push_url_or_fetch_url_and_sanitizes_userinfo() {
    let fixture = BareRemoteFixture::new(PUSH_URL_FIXTURE);
    let remote_path = fixture.remote.path().to_str().unwrap();
    fixture.local.remote(UPSTREAM, remote_path).unwrap();
    let mut config = fixture.local.config().unwrap();
    config.set_str(PUSH_URL_CONFIG_KEY, PUSH_URL_WITH_USERINFO).unwrap();

    let remotes = list_remote_push_urls(repo_path(&fixture)).unwrap();

    assert_eq!(remotes.len(), PUSH_URL_REMOTE_COUNT);
    let origin = remotes.iter().find(|remote| remote.name == ORIGIN).unwrap();
    assert_eq!(origin.sanitized_url, SANITIZED_PUSH_URL);
    let upstream = remotes.iter().find(|remote| remote.name == UPSTREAM).unwrap();
    assert_eq!(
        std::fs::canonicalize(&upstream.sanitized_url).unwrap(),
        fixture.remote.path().canonicalize().unwrap()
    );
}

#[test]
fn tracking_snapshot_uses_the_selected_fetch_refspec_and_tracking_oid() {
    let fixture = BareRemoteFixture::new(LIST_FIXTURE);
    let observed_oid = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let identity = git_engine::repository_identity(repo_path(&fixture)).unwrap();
    let outcome =
        capture_remote_tracking_snapshot(identity.to_str().unwrap(), TRACKING_REF).unwrap();
    let RemoteTrackingSnapshotOutcome::Snapshot(snapshot) = outcome else {
        panic!("configured tracking ref must resolve through its selected remote");
    };
    assert_eq!(snapshot.remote_ref_name, TRACKING_REF);
    assert_eq!(
        std::fs::canonicalize(&snapshot.sanitized_remote_url).unwrap(),
        fixture.remote.path().canonicalize().unwrap()
    );
    assert_eq!(snapshot.source_branch, MAIN_BRANCH);
    assert_eq!(snapshot.observed_oid, observed_oid.to_string());
}

#[test]
fn tracking_snapshot_refuses_non_tracking_references_and_missing_selected_remotes() {
    let invalid = BareRemoteFixture::new(REFUSAL_FIXTURE);
    let invalid_identity = git_engine::repository_identity(repo_path(&invalid)).unwrap();
    assert_eq!(
        capture_remote_tracking_snapshot(
            invalid_identity.to_str().unwrap(),
            NON_TRACKING_REFERENCE
        )
        .unwrap(),
        RemoteTrackingSnapshotOutcome::InvalidReference,
    );

    let missing_remote = BareRemoteFixture::new(REFUSAL_FIXTURE);
    {
        let mut config = missing_remote.local.config().unwrap();
        config.remove(&format!("remote.{ORIGIN}.url")).unwrap();
        config.remove(&format!("remote.{ORIGIN}.fetch")).unwrap();
    }
    let missing_identity = git_engine::repository_identity(repo_path(&missing_remote)).unwrap();
    assert_eq!(
        capture_remote_tracking_snapshot(missing_identity.to_str().unwrap(), TRACKING_REF).unwrap(),
        RemoteTrackingSnapshotOutcome::MissingRemote,
    );
}

#[test]
fn tracking_snapshot_propagates_ambiguous_remote_name_failure() {
    let fixture = BareRemoteFixture::new(REFUSAL_FIXTURE);
    let identity = git_engine::repository_identity(repo_path(&fixture)).unwrap();
    let remote_path = fixture.remote.path().to_str().unwrap();
    fixture.local.remote(AMBIGUOUS_REMOTE, remote_path).unwrap();
    fixture.local.config().unwrap().set_str(AMBIGUOUS_REMOTE_FETCH_KEY, FETCH_REFSPEC).unwrap();
    let lookup_error = fixture.local.branch_remote_name(TRACKING_REF).err().unwrap();
    assert_eq!(lookup_error.code(), git2::ErrorCode::Ambiguous);

    let error =
        capture_remote_tracking_snapshot(identity.to_str().unwrap(), TRACKING_REF).unwrap_err();
    assert!(matches!(error, Error::Git { operation: "remote_tracking_snapshot", .. }));
}

#[test]
fn fetch_updates_the_tracking_ref_and_reports_the_move() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    let before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let advanced = fixture.advance_remote();
    assert_ne!(advanced, before);
    let source = CountingCredentialSource::default();
    let outcome = fetch_remote(
        repo_path(&fixture),
        &fetch_request(),
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.remote_name, ORIGIN);
    assert_eq!(outcome.updates.len(), EXPECTED_FETCH_UPDATE_COUNT);
    let update = outcome.updates.first().expect("tracking update");
    assert_eq!(update.ref_name, TRACKING_REF);
    assert_eq!(update.old_oid, before.to_string());
    assert_eq!(update.new_oid, advanced.to_string());
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), advanced);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn fetch_checkpoint_fences_before_tracking_ref_publication() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    let before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let advanced = fixture.advance_remote();
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    let error = fetch_remote_with_checkpoint(
        repo_path(&fixture),
        &fetch_request(),
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            if phase == TransportCheckpointPhase::FetchBeforeTipUpdate {
                return Err(Error::Validation { reason: CHECKPOINT_REFUSAL.to_owned() });
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a revoked fetch checkpoint must stop transport publication");
    assert!(matches!(error, Error::Validation { reason } if reason == CHECKPOINT_REFUSAL));
    assert_eq!(phases.lock().unwrap().as_slice(), [TransportCheckpointPhase::FetchBeforeTipUpdate]);
    assert_ne!(advanced, before);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), before);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
    assert_eq!(source.authenticated(), ONE_COMPLETED_AUTHENTICATION);
}

#[test]
fn successful_fetch_reaches_pre_tip_checkpoint() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    let before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let advanced = fixture.advance_remote();
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    fetch_remote_with_checkpoint(
        repo_path(&fixture),
        &fetch_request(),
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("fetch checkpoint should permit transport publication");
    assert_eq!(
        phases.lock().unwrap().as_slice(),
        [
            TransportCheckpointPhase::FetchBeforeTipUpdate,
            TransportCheckpointPhase::FetchBeforeTipUpdate,
        ]
    );
    assert_ne!(advanced, before);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), advanced);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn fetch_tip_update_failure_after_checkpoint_is_a_transport_error() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    fixture.advance_remote();
    let source = CountingCredentialSource::default();
    let lock = fixture.local.path().join("refs/remotes/origin/main.lock");
    let phases = std::sync::Mutex::new(Vec::new());
    let error = fetch_remote_with_checkpoint(
        repo_path(&fixture),
        &fetch_request(),
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            std::fs::write(&lock, "checkpoint test lock").unwrap();
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("tip update failure follows the pre-tip checkpoint");
    assert_eq!(
        phases.lock().unwrap().as_slice(),
        [
            TransportCheckpointPhase::FetchBeforeTipUpdate,
            TransportCheckpointPhase::FetchBeforeTipUpdate,
        ]
    );
    assert!(matches!(error, Error::Git { operation, .. } if operation == "fetch"));
    std::fs::remove_file(lock).unwrap();
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[cfg(unix)]
#[test]
fn push_reports_remote_ref_moved_by_post_receive_hook() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let initial = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let local = advance_local(&fixture);
    assert_ne!(local, initial);
    let parent = fixture.remote.find_commit(initial).unwrap();
    let tree = parent.tree().unwrap();
    let moved = fixture
        .remote
        .commit(None, &test_signature(), &test_signature(), "post receive move", &tree, &[&parent])
        .unwrap();
    common::script_fixture::write_executable(
        &fixture.remote.path().join("hooks/post-receive"),
        &format!("#!/bin/sh\ngit update-ref {MAIN_REF} {moved}\n"),
    );
    let source = CountingCredentialSource::default();
    let outcome = push_branch(
        repo_path(&fixture),
        &push_request(false),
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.remote_name, ORIGIN);
    assert_eq!(outcome.branch_name, MAIN_BRANCH);
    assert_eq!(outcome.local_oid, local.to_string());
    assert_eq!(outcome.advertised_remote_oid, Some(initial.to_string()));
    assert_eq!(outcome.remote_oid, Some(moved.to_string()));
    let json = serde_json::to_value(&outcome).unwrap();
    assert_eq!(json["advertisedRemoteOid"], initial.to_string());
    assert_eq!(json["remoteOid"], moved.to_string());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), moved);
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[cfg(unix)]
#[test]
fn push_reports_unknown_remote_oid_when_post_receive_deletes_ref() {
    let fixture = BareRemoteFixture::new("remotes-push-deleted-by-hook");
    let local = advance_local(&fixture);
    common::script_fixture::write_executable(
        &fixture.remote.path().join("hooks/post-receive"),
        &format!("#!/bin/sh\ngit update-ref -d {MAIN_REF}\n"),
    );
    let outcome = push_branch(
        repo_path(&fixture),
        &push_request(false),
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.local_oid, local.to_string());
    assert_eq!(outcome.remote_oid, None);
    assert!(outcome.warnings.contains(&PushWarning::RemoteOidUnknown));
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
}

#[test]
fn successful_push_updates_tracking_ref_and_branch_list() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let initial = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let local = advance_local(&fixture);
    assert_ne!(local, initial);
    let before = git_engine::list_branches(repo_path(&fixture)).unwrap();
    let branch = before.iter().find(|branch| branch.full_name == MAIN_REF).unwrap();
    assert_eq!(branch.ahead, 1);

    push_branch(
        repo_path(&fixture),
        &push_request(false),
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), local);
    let after = git_engine::list_branches(repo_path(&fixture)).unwrap();
    let branch = after.iter().find(|branch| branch.full_name == MAIN_REF).unwrap();
    assert_eq!(branch.ahead, 0);
    assert_eq!(branch.behind, 0);
    let tracking = after.iter().find(|branch| branch.full_name == TRACKING_REF).unwrap();
    assert_eq!(tracking.target_sha, local.to_string());
}

#[test]
fn push_reports_stale_tracking_ref_after_remote_accepts_upload() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let tracking_before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let local = advance_local(&fixture);
    let lock = fixture.local.path().join("refs/remotes/origin/main.lock");
    std::fs::write(&lock, "tracking update blocked").unwrap();

    let outcome = push_branch(
        repo_path(&fixture),
        &push_request(false),
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), tracking_before);
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    std::fs::remove_file(lock).unwrap();
}

#[test]
fn refspec_push_updates_tracking_ref_with_caller_config() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let initial = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let local = advance_local(&fixture);
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
    };

    push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();

    assert_ne!(local, initial);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), local);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
}

#[test]
fn rejected_push_preserves_tracking_ref() {
    let fixture = BareRemoteFixture::new(REFUSAL_FIXTURE);
    let tracking = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    fixture.diverge();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
    };

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap_err();

    assert!(matches!(error, Error::PushNonFastForward { .. }));
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), tracking);
}

#[test]
fn push_uses_configured_fetch_mapping_for_tracking_ref() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let initial = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    fixture
        .local
        .config()
        .unwrap()
        .set_str(ORIGIN_FETCH_CONFIG_KEY, MAIN_ALIAS_FETCH_REFSPEC)
        .unwrap();
    let local = advance_local(&fixture);

    push_branch(
        repo_path(&fixture),
        &push_request(false),
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(fixture.local.refname_to_id(ALIAS_TRACKING_REF).unwrap(), local);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), initial);
}

#[test]
fn push_checkpoint_fences_before_remote_ref_publication() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let local = advance_local(&fixture);
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    let error = push_branch_with_checkpoint(
        repo_path(&fixture),
        &push_request(false),
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            if phase == TransportCheckpointPhase::PushBeforeUpload {
                return Err(Error::Validation { reason: CHECKPOINT_REFUSAL.to_owned() });
            }
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a revoked push checkpoint must stop remote ref publication");
    assert!(matches!(error, Error::Validation { reason } if reason == CHECKPOINT_REFUSAL));
    assert_eq!(phases.lock().unwrap().as_slice(), [TransportCheckpointPhase::PushBeforeUpload]);
    assert_ne!(local, before);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn push_checkpoint_refusal_skips_pre_push_hook() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    advance_local(&fixture);
    install_pre_push_hook(
        &fixture.local,
        &format!("#!/bin/sh\n: > {CHECKPOINT_HOOK_MARKER}\nexit 1\n"),
    );
    let marker = fixture.local.workdir().unwrap().join(CHECKPOINT_HOOK_MARKER);
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    let error = push_branch_with_checkpoint(
        repo_path(&fixture),
        &push_request(false),
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            Err(Error::Validation { reason: CHECKPOINT_REFUSAL.to_owned() })
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("checkpoint refusal must skip the pre-push hook");
    assert!(matches!(error, Error::Validation { reason } if reason == CHECKPOINT_REFUSAL));
    assert_eq!(phases.lock().unwrap().as_slice(), [TransportCheckpointPhase::PushBeforeUpload]);
    assert!(!marker.exists());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn successful_push_reaches_pre_upload_checkpoint() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let local = advance_local(&fixture);
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    push_branch_with_checkpoint(
        repo_path(&fixture),
        &push_request(false),
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            Ok(())
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("push checkpoint should permit transport publication");
    assert_eq!(
        phases.lock().unwrap().as_slice(),
        [
            TransportCheckpointPhase::PushBeforeUpload,
            TransportCheckpointPhase::PushBeforeUpload,
            TransportCheckpointPhase::PushBeforeUpload,
        ]
    );
    assert_ne!(local, before);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn diverged_push_is_refused_as_non_fast_forward() {
    let fixture = BareRemoteFixture::new(REFUSAL_FIXTURE);
    let (local, remote) = fixture.diverge();
    assert_ne!(local, remote);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
    let source = CountingCredentialSource::default();
    let error = push_branch(
        repo_path(&fixture),
        &push_request(false),
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("non-fast-forward push must be refused");
    match error {
        Error::PushNonFastForward { remote_name, branch_name, remote_oid, local_oid } => {
            assert_eq!(remote_name, ORIGIN);
            assert_eq!(branch_name, MAIN_BRANCH);
            assert_eq!(remote_oid, Some(remote.to_string()));
            assert_eq!(local_oid, local.to_string());
        }
        other => panic!("expected a non-fast-forward refusal, got {other}"),
    }
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
    assert_eq!(source.authenticated(), ONE_COMPLETED_AUTHENTICATION);
}

#[test]
fn explicit_force_overwrites_a_diverged_remote_branch() {
    let fixture = BareRemoteFixture::new(FORCE_FIXTURE);
    let (local, remote) = fixture.diverge();
    assert_ne!(local, remote);
    let source = CountingCredentialSource::default();
    let outcome = push_branch(
        repo_path(&fixture),
        &push_request(true),
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.local_oid, local.to_string());
    assert_eq!(outcome.advertised_remote_oid, Some(remote.to_string()));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn malformed_remote_and_ref_names_are_rejected_before_any_transport() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let source = CountingCredentialSource::default();
    let path = repo_path(&fixture);
    let mut rejected = Vec::new();

    let mut request = fetch_request();
    request.remote_name = INVALID_REMOTE_NAME.to_string();
    rejected.push(
        fetch_remote(path, &request, &source, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .expect_err("invalid remote name"),
    );

    let mut request = fetch_request();
    request.refspecs = Vec::new();
    rejected.push(
        fetch_remote(path, &request, &source, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .expect_err("missing refspec"),
    );

    let mut request = fetch_request();
    request.refspecs = vec![INVALID_REFSPEC.to_string()];
    rejected.push(
        fetch_remote(path, &request, &source, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .expect_err("invalid refspec"),
    );

    let mut request = push_request(false);
    request.branch_name = INVALID_BRANCH_NAME.to_string();
    rejected.push(
        push_branch(path, &request, &source, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .expect_err("invalid branch name"),
    );

    let mut request = push_request(false);
    request.remote_name = INVALID_REMOTE_NAME.to_string();
    rejected.push(
        push_branch(path, &request, &source, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .expect_err("invalid push remote name"),
    );

    assert!(!rejected.is_empty());
    for error in &rejected {
        assert!(matches!(error, Error::Validation { .. }), "expected validation, got {error}");
    }
    let mut reasons: Vec<String> = rejected.iter().map(ToString::to_string).collect();
    reasons.sort();
    reasons.dedup();
    assert!(
        reasons.len() >= DISTINCT_VALIDATION_RULES,
        "expected one refusal per validation rule, got {reasons:?}"
    );
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn pushing_an_unknown_branch_fails_before_contacting_the_remote() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let source = CountingCredentialSource::default();
    let mut request = push_request(false);
    request.branch_name = UNKNOWN_BRANCH.to_string();
    let error = push_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("unknown branch must fail");
    assert!(matches!(error, Error::Git { .. }), "expected a git lookup failure, got {error}");
    match error {
        Error::Git { operation, detail } => {
            assert_eq!(operation, FIND_LOCAL_BRANCH_OPERATION);
            assert!(!detail.is_empty());
        }
        other => panic!("expected a git lookup failure, got {other}"),
    }
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn branch_push_ignores_a_same_named_local_tag() {
    let fixture = BareRemoteFixture::new(AMBIGUOUS_SOURCE_FIXTURE);
    let commit =
        fixture.local.find_commit(fixture.local.head().unwrap().target().unwrap()).unwrap();
    fixture.local.tag_lightweight(MAIN_BRANCH, commit.as_object(), false).unwrap();
    let local = advance_local(&fixture);
    let source = CountingCredentialSource::default();

    let outcome = push_branch(
        repo_path(&fixture),
        &push_request(false),
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.branch_name, MAIN_BRANCH);
    assert_eq!(outcome.local_oid, local.to_string());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
    assert!(fixture.remote.find_reference(&format!("refs/tags/{MAIN_BRANCH}")).is_err());
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn push_refspec_still_rejects_a_source_naming_both_branch_and_tag() {
    let fixture = BareRemoteFixture::new(AMBIGUOUS_SOURCE_FIXTURE);
    let source = CountingCredentialSource::default();
    let commit =
        fixture.local.find_commit(fixture.local.head().unwrap().target().unwrap()).unwrap();
    fixture.local.tag_lightweight(MAIN_BRANCH, commit.as_object(), false).unwrap();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
    };

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Validation { reason } if reason == AMBIGUOUS_PUSH_SOURCE));
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

fn tag_push_refspec(tag_name: &str) -> PushRefspecRequest {
    PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: tag_name.to_string(),
        destination_branch: tag_name.to_string(),
        expected_remote_oid: None,
    }
}

#[test]
fn non_force_lightweight_tag_push_is_refused_even_when_the_remote_tag_is_an_ancestor() {
    let fixture = BareRemoteFixture::new(LIGHTWEIGHT_TAG_FIXTURE);
    let base = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture
        .remote
        .reference(&format!("refs/tags/{LIGHTWEIGHT_TAG_NAME}"), base, false, "")
        .unwrap();
    let local = advance_local(&fixture);
    let commit = fixture.local.find_commit(local).unwrap();
    fixture.local.tag_lightweight(LIGHTWEIGHT_TAG_NAME, commit.as_object(), false).unwrap();
    let source = CountingCredentialSource::default();
    let request = tag_push_refspec(LIGHTWEIGHT_TAG_NAME);

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a non-force tag push must be refused when the remote tag differs");
    match error {
        Error::PushRejected { remote_name, rejections } => {
            assert_eq!(remote_name, ORIGIN);
            assert_eq!(rejections.len(), 1);
            assert_eq!(rejections[0].ref_name, format!("refs/tags/{LIGHTWEIGHT_TAG_NAME}"));
            assert_eq!(rejections[0].reason, PUSH_TAG_ALREADY_EXISTS);
        }
        other => panic!("expected a typed tag-exists rejection, got {other}"),
    }
    assert_eq!(
        fixture.remote.refname_to_id(&format!("refs/tags/{LIGHTWEIGHT_TAG_NAME}")).unwrap(),
        base
    );
}

#[test]
fn non_force_annotated_tag_push_is_refused_when_the_remote_tag_is_retargeted() {
    let fixture = BareRemoteFixture::new(ANNOTATED_TAG_FIXTURE);
    let base = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let base_commit = fixture.remote.find_commit(base).unwrap();
    let remote_tag = fixture
        .remote
        .tag(
            ANNOTATED_TAG_NAME,
            base_commit.as_object(),
            &test_signature(),
            ANNOTATED_TAG_MESSAGE,
            false,
        )
        .unwrap();
    let local = advance_local(&fixture);
    let local_commit = fixture.local.find_commit(local).unwrap();
    fixture
        .local
        .tag(
            ANNOTATED_TAG_NAME,
            local_commit.as_object(),
            &test_signature(),
            ANNOTATED_TAG_MESSAGE,
            false,
        )
        .unwrap();
    let source = CountingCredentialSource::default();
    let request = tag_push_refspec(ANNOTATED_TAG_NAME);

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a retargeted annotated tag must be refused cleanly, not via git_merge_base");
    match error {
        Error::PushRejected { remote_name, rejections } => {
            assert_eq!(remote_name, ORIGIN);
            assert_eq!(rejections.len(), 1);
            assert_eq!(rejections[0].ref_name, format!("refs/tags/{ANNOTATED_TAG_NAME}"));
            assert_eq!(rejections[0].reason, PUSH_TAG_ALREADY_EXISTS);
        }
        other => panic!("expected a typed tag-exists rejection, got {other}"),
    }
    assert_eq!(
        fixture.remote.refname_to_id(&format!("refs/tags/{ANNOTATED_TAG_NAME}")).unwrap(),
        remote_tag
    );
}

#[test]
fn repeating_a_tag_push_at_the_same_oid_is_a_no_op_success() {
    let fixture = BareRemoteFixture::new(TAG_NOOP_FIXTURE);
    let base = fixture.local.head().unwrap().target().unwrap();
    let commit = fixture.local.find_commit(base).unwrap();
    fixture.local.tag_lightweight(LIGHTWEIGHT_TAG_NAME, commit.as_object(), false).unwrap();
    let source = CountingCredentialSource::default();
    let request = tag_push_refspec(LIGHTWEIGHT_TAG_NAME);

    push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(
        fixture.remote.refname_to_id(&format!("refs/tags/{LIGHTWEIGHT_TAG_NAME}")).unwrap(),
        base
    );

    let outcome = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("an up-to-date tag push must be a no-op success");
    assert_eq!(outcome.local_oid, base.to_string());
    assert_eq!(outcome.advertised_remote_oid, Some(base.to_string()));
    assert_eq!(
        fixture.remote.refname_to_id(&format!("refs/tags/{LIGHTWEIGHT_TAG_NAME}")).unwrap(),
        base
    );
}

#[test]
fn pushing_an_overlong_source_is_rejected_before_transport() {
    let fixture = BareRemoteFixture::new(LONG_SOURCE_FIXTURE);
    let source = CountingCredentialSource::default();
    let mut request = push_request(false);
    request.branch_name = "a".repeat(TOO_LONG_SOURCE_LENGTH);

    let error = push_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn list_remotes_strips_userinfo_from_a_configured_remote_url() {
    let fixture = BareRemoteFixture::new(SANITIZE_FIXTURE);
    configure_upstream(&fixture, USERINFO_REMOTE_URL);
    let configured = fixture.local.remotes().unwrap().len();
    let entries = list_remotes(repo_path(&fixture)).unwrap();
    assert!(!entries.is_empty());
    assert_eq!(entries.len(), configured);
    let upstream = entries.iter().find(|entry| entry.name == UPSTREAM).expect("upstream entry");
    assert_eq!(upstream.sanitized_url, SANITIZED_REMOTE_URL);
    assert!(!upstream.sanitized_url.contains(REMOTE_USERNAME));
    assert!(!upstream.sanitized_url.contains(REMOTE_TOKEN));
}

#[test]
fn a_remote_url_with_userinfo_never_reaches_an_error_message() {
    let fixture = BareRemoteFixture::new(USERINFO_FIXTURE);
    configure_upstream(&fixture, UNRESOLVABLE_FILE_URL);
    let source = CountingCredentialSource::default();
    let mut request = fetch_request();
    request.remote_name = UPSTREAM.to_string();
    let error = fetch_remote(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("an unresolvable filesystem remote must fail");
    let rendered = error.to_string();
    assert!(!rendered.contains(REMOTE_USERNAME), "error leaked the username: {rendered}");
    assert!(!rendered.contains(REMOTE_TOKEN), "error leaked the token: {rendered}");
    assert!(rendered.contains(SANITIZED_FILE_URL), "error must name the sanitized URL: {rendered}");
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn a_fetch_refspec_writing_local_branches_is_refused_before_transport() {
    let fixture = BareRemoteFixture::new(FETCH_DESTINATION_FIXTURE);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let source = CountingCredentialSource::default();
    let mut request = fetch_request();
    request.refspecs = vec![LOCAL_DESTINATION_REFSPEC.to_string()];
    let error = fetch_remote(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a fetch refspec writing local branches must be refused");
    match error {
        Error::Validation { reason } => {
            assert!(reason.contains(LOCAL_DESTINATION_REFSPEC), "unexpected reason: {reason}");
        }
        other => panic!("expected a validation refusal, got {other}"),
    }
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn first_push_to_an_empty_bare_remote_advertises_no_previous_oid() {
    for use_file_url in [false, true] {
        let fixture = BareRemoteFixture::new("remotes-empty-first-push");
        let remote_path = fixture.root().join("empty.git");
        let remote = git2::Repository::init_bare(&remote_path).unwrap();
        assert!(remote.is_empty().unwrap());
        remote.set_head(MAIN_REF).unwrap();
        let path = remote_path.to_str().unwrap();
        let url = if use_file_url { format!("file://{path}") } else { path.to_string() };
        fixture.local.remote_set_url(ORIGIN, &url).unwrap();
        let local = fixture.local.refname_to_id(MAIN_REF).unwrap();
        let source = CountingCredentialSource::default();
        let outcome = push_branch(
            repo_path(&fixture),
            &push_request(false),
            &source,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert_eq!(outcome.advertised_remote_oid, None);
        assert_eq!(outcome.remote_oid, Some(local.to_string()));
        assert_eq!(outcome.local_oid, local.to_string());
        assert_eq!(remote.refname_to_id(MAIN_REF).unwrap(), local);
        assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
    }
}

fn delete_request(fixture: &BareRemoteFixture) -> DeleteRemoteBranchRequest {
    DeleteRemoteBranchRequest {
        remote_name: ORIGIN.to_string(),
        branch_name: MAIN_BRANCH.to_string(),
        expected_remote_oid: Some(fixture.remote.refname_to_id(MAIN_REF).unwrap().to_string()),
    }
}

#[test]
fn delete_remote_branch_deletes_advertised_branch_and_reports_oid() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let request = delete_request(&fixture);
    let source = CountingCredentialSource::default();
    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advertised remote branch must be deleted");
    assert_eq!(outcome.remote_name, ORIGIN);
    assert_eq!(outcome.branch_name, MAIN_BRANCH);
    assert_eq!(outcome.deleted_remote_oid, request.expected_remote_oid.unwrap());
    assert_eq!(
        fixture.remote.refname_to_id(MAIN_REF).expect_err("branch must be absent").code(),
        git2::ErrorCode::NotFound
    );
    assert!(fixture.local.find_reference(TRACKING_REF).is_err());
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn delete_remote_branch_reports_stale_tracking_ref_after_remote_accepts_deletion() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let request = delete_request(&fixture);
    let tracking_before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let lock = fixture.local.path().join("refs/remotes/origin/main.lock");
    std::fs::write(&lock, "tracking deletion blocked").unwrap();

    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), tracking_before);
    assert!(outcome.warnings.contains(&PushWarning::TrackingRefStale));
    std::fs::remove_file(lock).unwrap();
}

#[test]
fn delete_remote_branch_without_local_tracking_ref_uses_explicit_remote_and_branch() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let request = delete_request(&fixture);
    fixture.local.find_reference(TRACKING_REF).unwrap().delete().unwrap();
    assert!(fixture.local.find_reference(TRACKING_REF).is_err());
    let source = CountingCredentialSource::default();

    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("explicit remote and branch identify the advertised branch");
    assert_eq!(outcome.branch_name, MAIN_BRANCH);
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
}

#[test]
fn delete_remote_branch_without_lease_deletes_advanced_branch() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let mut request = delete_request(&fixture);
    let advanced = fixture.advance_remote();
    request.expected_remote_oid = None;
    let source = CountingCredentialSource::default();

    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(outcome.deleted_remote_oid, advanced.to_string());
    assert!(fixture.remote.find_reference(MAIN_REF).is_err());
}

#[test]
fn delete_remote_branch_without_lease_refuses_move_after_pre_push_hook() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let moved = fixture.advance_remote();
    fixture.remote.reference(MAIN_REF, before, true, FIXTURE_REFLOG).unwrap();
    let hook = format!(
        "#!/bin/sh\ncat > \"$PWD/hook-input\"\nenv -u GIT_DIR -u GIT_WORK_TREE git --git-dir=\"$2\" update-ref {MAIN_REF} {moved} {before}\n"
    );
    install_pre_push_hook(&fixture.local, &hook);
    let mut request = delete_request(&fixture);
    request.expected_remote_oid = None;
    let source = CountingCredentialSource::default();

    let error = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a move after the hook sees the old OID must refuse deletion");
    assert!(matches!(error, Error::RemoteBranchDeleteRefused {
        expected_remote_oid, advertised_remote_oid: Some(observed), ..
    } if expected_remote_oid == before.to_string() && observed == moved.to_string()));
    assert_eq!(
        fs::read_to_string(fixture.local.workdir().unwrap().join("hook-input")).unwrap(),
        format!("(delete) {} {MAIN_REF} {before}\n", "0".repeat(before.to_string().len()))
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), moved);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn delete_remote_branch_refuses_absent_remote_branch() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let mut request = delete_request(&fixture);
    request.branch_name = UNKNOWN_BRANCH.to_string();
    let source = CountingCredentialSource::default();
    let error = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("an absent remote branch must be refused");
    assert!(matches!(error, Error::RemoteBranchDeleteRefused {
        remote_name, branch_name, expected_remote_oid, advertised_remote_oid: None,
    } if remote_name == ORIGIN && branch_name == UNKNOWN_BRANCH
        && expected_remote_oid == request.expected_remote_oid.as_deref().unwrap()));
    assert_eq!(
        fixture.remote.refname_to_id(MAIN_REF).unwrap().to_string(),
        request.expected_remote_oid.unwrap()
    );
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
    assert_eq!(source.authenticated(), ONE_COMPLETED_AUTHENTICATION);
}

#[test]
fn delete_remote_branch_refuses_moved_advertised_oid_without_deleting() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let request = delete_request(&fixture);
    let moved = fixture.advance_remote();
    assert_ne!(moved.to_string(), request.expected_remote_oid.as_deref().unwrap());
    let source = CountingCredentialSource::default();
    let error = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a stale confirmation must not delete the branch");
    assert!(matches!(error, Error::RemoteBranchDeleteRefused {
        remote_name, branch_name, expected_remote_oid, advertised_remote_oid: Some(observed),
    } if remote_name == ORIGIN && branch_name == MAIN_BRANCH
        && expected_remote_oid == request.expected_remote_oid.as_deref().unwrap() && observed == moved.to_string()));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), moved);
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
    assert_eq!(source.authenticated(), ONE_COMPLETED_AUTHENTICATION);
}

#[test]
fn delete_remote_branch_refuses_invalid_branch_before_connection() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let mut request = delete_request(&fixture);
    request.branch_name = INVALID_BRANCH_NAME.to_string();
    fixture.local.remote_set_url(ORIGIN, UNREACHABLE_REMOTE_URL).unwrap();
    let source = CountingCredentialSource::default();
    let error = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("invalid branch must fail before connecting to unreachable remote");
    assert!(matches!(error, Error::Validation { .. }));
    assert_eq!(
        fixture.remote.refname_to_id(MAIN_REF).unwrap().to_string(),
        request.expected_remote_oid.unwrap()
    );
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn delete_remote_branch_refuses_malformed_expected_oid_before_connection() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let mut request = delete_request(&fixture);
    request.expected_remote_oid = Some(INVALID_EXPECTED_OID.to_string());
    fixture.local.remote_set_url(ORIGIN, UNREACHABLE_REMOTE_URL).unwrap();
    let source = CountingCredentialSource::default();
    let error = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("invalid oid must fail before connecting to unreachable remote");
    assert!(matches!(error, Error::Validation { .. }));
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn delete_remote_branch_checkpoint_refusal_preserves_remote_branch() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    install_pre_push_hook(&fixture.local, "#!/bin/sh\nexit 1\n");
    let request = delete_request(&fixture);
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    let error = delete_remote_branch_with_checkpoint(
        repo_path(&fixture),
        &request,
        &source,
        &|phase| {
            phases.lock().unwrap().push(phase);
            Err(Error::Validation { reason: CHECKPOINT_REFUSAL.to_string() })
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("checkpoint refusal must preserve remote branch");
    assert!(matches!(error, Error::Validation { reason } if reason == CHECKPOINT_REFUSAL));
    assert_eq!(phases.lock().unwrap().as_slice(), [TransportCheckpointPhase::PushBeforeUpload]);
    assert_eq!(
        fixture.remote.refname_to_id(MAIN_REF).unwrap().to_string(),
        request.expected_remote_oid.unwrap()
    );
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn delete_remote_branch_selects_explicit_ref_despite_tracking_alias() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let mut request = delete_request(&fixture);
    let oid = Oid::from_str(request.expected_remote_oid.as_deref().unwrap()).unwrap();
    fixture.remote.reference(ACTUAL_REF, oid, false, FIXTURE_REFLOG).unwrap();
    fixture.remote.reference(ALIAS_REF, oid, false, FIXTURE_REFLOG).unwrap();
    fixture.local.config().unwrap().set_str(ORIGIN_FETCH_CONFIG_KEY, ALIAS_FETCH_REFSPEC).unwrap();
    request.branch_name = ALIAS_BRANCH.to_string();
    let source = CountingCredentialSource::default();
    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("explicit branch selects the matching advertised ref");
    assert_eq!(outcome.branch_name, ALIAS_BRANCH);
    assert_eq!(fixture.remote.refname_to_id(ACTUAL_REF).unwrap(), oid);
    assert!(fixture.remote.find_reference(ALIAS_REF).is_err());
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

#[test]
fn delete_remote_branch_selects_explicit_remote_despite_overlapping_names() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let mut request = delete_request(&fixture);
    let oid = Oid::from_str(request.expected_remote_oid.as_deref().unwrap()).unwrap();
    fixture.remote.reference(OVERLAPPING_REF, oid, false, FIXTURE_REFLOG).unwrap();
    fixture.local.remote(SLASH_REMOTE_NAME, fixture.remote.path().to_str().unwrap()).unwrap();
    request.branch_name = OVERLAPPING_BRANCH.to_string();
    let source = CountingCredentialSource::default();
    let outcome = delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("explicit remote selects the requested advertised ref");
    assert_eq!(outcome.remote_name, ORIGIN);
    assert_eq!(outcome.branch_name, OVERLAPPING_BRANCH);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), oid);
    assert!(fixture.remote.find_reference(OVERLAPPING_REF).is_err());
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}
