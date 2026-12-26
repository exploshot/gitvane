use crate::common;

use std::{
    fs,
    io::Write,
    sync::atomic::{AtomicUsize, Ordering},
};

use common::{
    bare_remote::{
        BARE_DIRECTORY, BareRemoteFixture, FETCH_REFSPEC, LOCAL_CONTENT, LOCAL_MESSAGE,
        MAIN_BRANCH, MAIN_REF, ORIGIN, TRACKED_FILE, TRACKING_REF,
    },
    commit_all, install_pre_push_hook, test_signature, write_file,
};
use git_engine::{
    CredentialRequest, CredentialSource, DeleteRemoteBranchRequest, FetchRequest, GitCredential,
    PushOutcome, PushRefspecRequest, PushRequest, TransportCheckpointPhase, delete_remote_branch,
    delete_remote_branch_with_checkpoint, fetch_remote, fetch_remote_with_checkpoint,
    list_remote_push_urls, list_remotes, push_branch, push_branch_with_checkpoint,
    push_refspec_with_checkpoint,
};
#[cfg(unix)]
use git_engine::{list_remote_url_views_pinned, repository_metadata, with_repository_binding};
use git2::{Oid, WorktreeAddOptions};
use shared_errors::{AutomaticFetchRefusal, Error, Result, StackRejection};
use shared_types::{RejectedPush, RemoteCommitLoss};

const DELETE_FIXTURE: &str = "remotes-delete";
const ORIGIN_FETCH_CONFIG_KEY: &str = "remote.origin.fetch";
const FIXTURE_REFLOG: &str = "fixture remote branch";
#[cfg(all(unix, not(target_os = "macos")))]
const UNREACHABLE_REMOTE_URL: &str = "https://127.0.0.1:1/invalid.git";
const LIST_FIXTURE: &str = "remotes-list";
const LINKED_REMOTE_WORKTREE: &str = "linked-remotes";
const COLON_REMOTE_WORKTREE: &str = "linked:colon";
const GITLAB_REMOTE: &str = "gitlab";
const SSH_REMOTE: &str = "ssh";
const SCP_REMOTE: &str = "scp";
const PROVIDER_REMOTE_CASES: [(&str, &str, &str); 4] = [
    (
        ORIGIN,
        "https://github.com/exploshot/gitvane.git",
        "https://github.com/exploshot/gitvane.git",
    ),
    (GITLAB_REMOTE, "gitlab.com:exploshot/gitvane.git", "gitlab.com:exploshot/gitvane.git"),
    (
        SSH_REMOTE,
        "ssh://git@github.com/exploshot/gitvane.git",
        "ssh://git@github.com/exploshot/gitvane.git",
    ),
    (SCP_REMOTE, "git@gitlab.com:exploshot/gitvane.git", "git@gitlab.com:exploshot/gitvane.git"),
];
const FETCH_FIXTURE: &str = "remotes-fetch";
const RELATIVE_FIXTURE: &str = "remotes-relative";
const RELATIVE_BARE_CLONE: &str = "relative-bare.git";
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
const DISTINCT_VALIDATION_RULES: usize = 4;
const USERINFO_FIXTURE: &str = "remotes-userinfo";
const FETCH_DESTINATION_FIXTURE: &str = "remotes-fetch-destination";
const UPSTREAM: &str = "upstream";
const REMOTE_USERNAME: &str = "s3cretuser";
const REMOTE_TOKEN: &str = "t0kenvalue";
const UNRESOLVABLE_FILE_URL: &str = "file://s3cretuser:t0kenvalue@example.test/org/repo.git";
const SANITIZED_FILE_URL: &str = "file://example.test/org/repo.git";
const LOCAL_DESTINATION_REFSPEC: &str = "+refs/heads/*:refs/heads/*";
const URL_CONFIG_KEY: &str = "remote.upstream.url";
const FETCH_CONFIG_KEY: &str = "remote.upstream.fetch";
const CHECKPOINT_REFUSAL: &str = "lease fence rejected transport publication";
const PUSH_URL_FIXTURE: &str = "remotes-push-url-list";
const PUSH_URL_REMOTE_COUNT: usize = 2;
const PUSH_URL_CONFIG_KEY: &str = "remote.origin.pushurl";
const PUSH_URL_WITH_USERINFO: &str = "https://push-user:push-token@example.test/org/push.git";
const SANITIZED_PUSH_URL: &str = "https://example.test/org/push.git";
const AMBIGUOUS_SOURCE_FIXTURE: &str = "remotes-ambiguous-source";
const PUSH_TAG_ALREADY_EXISTS: &str = "already exists";
const ANNOTATED_TAG_FIXTURE: &str = "remotes-tag-annotated";
const ANNOTATED_TAG_NAME: &str = "v2";
const ANNOTATED_TAG_MESSAGE: &str = "release";
const CALLER_FETCH_CASE: &str = "GITVANE_CALLER_FETCH_CASE";
const CALLER_REFSPEC: &str = "+refs/heads/side:refs/remotes/origin/side";
const CALLER_TRACKING: &str = "refs/remotes/origin/side";
const CALLER_SIDE: &str = "refs/heads/side";

#[test]
fn caller_fetch_refspecs_read_large_config_in_process() {
    let fixture = BareRemoteFixture::new("caller-fetch-output-limit");
    let config_path = fixture.local.path().join("config");
    let repeated = format!("\tfetch = {FETCH_REFSPEC}\n").repeat(FETCH_CONFIG_REPETITIONS);
    assert!(repeated.len() > FETCH_CONFIG_OUTPUT_LIMIT_BYTES);
    let mut config = fs::OpenOptions::new().append(true).open(config_path).unwrap();
    config.write_all(format!("\n[remote \"{ORIGIN}\"]\n{repeated}").as_bytes()).unwrap();

    for policy in [
        git_engine::GitEnvironmentPolicy::HonourCaller,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ] {
        let values =
            git_engine::configured_fetch_refspecs(repo_path(&fixture), ORIGIN, policy).unwrap();
        assert!(values.len() >= FETCH_CONFIG_REPETITIONS);
        assert_eq!(
            &values[values.len() - FETCH_CONFIG_REPETITIONS..],
            vec![FETCH_REFSPEC; FETCH_CONFIG_REPETITIONS]
        );
    }
}

#[test]
fn caller_only_remote_pushes_like_stock_git() {
    const CALLER: &str = "caller";
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(&[("remote.caller.url", "placeholder".into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-only-push");
    let target_path = fixture.root().join("caller-push.git");
    let target = git2::Repository::init_bare(&target_path).unwrap();
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_0", &target_path) };
    let stock_output = test_support::git_command(repo_path(&fixture))
        .args(["push", CALLER, "main:main"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let pushed = push_branch(
        repo_path(&fixture),
        &PushRequest {
            remote_name: CALLER.into(),
            branch_name: MAIN_BRANCH.into(),
            lfs_allowed: Vec::new(),
        },
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap();
    assert_eq!(pushed.local_oid, target.refname_to_id(MAIN_REF).unwrap().to_string());
}

fn caller_fetch_child(values: &[(&str, String)]) {
    let test = test_support::this_test();
    let mut command = test_support::test_process(&test);
    command.arg("--nocapture");
    command.env(CALLER_FETCH_CASE, &test);
    command.env("GIT_CONFIG_COUNT", values.len().to_string());
    for (index, (key, value)) in values.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{index}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    test_support::assert_one_test_ran(&command.output().unwrap());
}

#[test]
fn caller_fetch_refspec_matches_stock_git() {
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(&[(ORIGIN_FETCH_CONFIG_KEY, CALLER_REFSPEC.into())]);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-fetch-refspec");
    let stock_path = fixture.root().join("stock-refspec");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference(CALLER_SIDE, oid, true, "fixture").unwrap();
    let stock_output =
        test_support::git_command(&stock_path).args(["fetch", ORIGIN]).output().unwrap();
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
fn caller_fetch_prune_matches_stock_git() {
    if std::env::var_os(CALLER_FETCH_CASE).is_none() {
        caller_fetch_child(&[("fetch.prune", "true".into())]);
        return;
    }
    assert_prune_matches_stock_git("caller-fetch-prune");
}

fn assert_prune_matches_stock_git(name: &str) {
    let fixture = BareRemoteFixture::new(name);
    let stock_path = fixture.root().join("stock-prune");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let oid = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference(CALLER_SIDE, oid, true, "fixture").unwrap();
    for repo in [&fixture.local, &stock] {
        let output = test_support::git_command(repo.workdir().unwrap())
            .args(["fetch", ORIGIN])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(repo.find_reference(CALLER_TRACKING).is_ok());
    }
    fixture.remote.find_reference(CALLER_SIDE).unwrap().delete().unwrap();
    let stock_output =
        test_support::git_command(&stock_path).args(["fetch", ORIGIN]).output().unwrap();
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

struct UnattendedSource;

impl CredentialSource for UnattendedSource {
    fn unattended(&self) -> bool {
        true
    }

    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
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
    fn fetch(
        &self,
        fixture: &BareRemoteFixture,
        request: &FetchRequest,
    ) -> Result<git_engine::FetchOutcome> {
        fetch_remote(
            repo_path(fixture),
            request,
            self,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    }

    fn push(&self, fixture: &BareRemoteFixture) -> Result<PushOutcome> {
        push_branch(
            repo_path(fixture),
            &push_request(),
            self,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    }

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
    test_support::stage(&fixture.local, TRACKED_FILE);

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

fn push_request() -> PushRequest {
    PushRequest {
        remote_name: ORIGIN.to_string(),
        branch_name: MAIN_BRANCH.to_string(),
        lfs_allowed: Vec::new(),
    }
}

#[test]
fn refspec_push_refuses_a_non_fast_forward_destination() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let (local, remote) = fixture.diverge();
    let source = CountingCredentialSource::default();
    let request = PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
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

const STUDIO_TRACKING_REF: &str = "refs/remotes/studio/NAME";

#[test]
fn push_refspec_accepts_a_full_ref_destination_outside_heads_and_tags() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let local = advance_local(&fixture);
    let request = PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: STUDIO_TRACKING_REF.to_string(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    };

    let outcome = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(outcome.branch_name, STUDIO_TRACKING_REF);
    assert_eq!(fixture.remote.refname_to_id(STUDIO_TRACKING_REF).unwrap(), local);
    assert!(fixture.local.find_reference(STUDIO_TRACKING_REF).is_err());
}

#[test]
fn push_refspec_refuses_a_non_fast_forward_full_ref_destination() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let (local, remote) = fixture.diverge();
    fixture.remote.reference(STUDIO_TRACKING_REF, remote, true, FIXTURE_REFLOG).unwrap();
    let request = PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: STUDIO_TRACKING_REF.to_string(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    };

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::PushNonFastForward { .. }));
    assert_eq!(fixture.remote.refname_to_id(STUDIO_TRACKING_REF).unwrap(), remote);
    assert_ne!(local, remote);
}

#[test]
fn push_refspec_full_ref_heads_destination_matches_short_branch_name_protection() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let (local, remote) = fixture.diverge();
    let request = PushRefspecRequest {
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: format!("refs/heads/{MAIN_BRANCH}"),
        expected_local_oid: None,
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    };

    let error = push_refspec_with_checkpoint(
        repo_path(&fixture),
        &request,
        &CountingCredentialSource::default(),
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(error, Error::PushNonFastForward { .. }));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
    assert_ne!(local, remote);
}

#[test]
fn push_refspec_refuses_an_existing_tag_and_case_variants_of_guarded_refs() {
    const TAG_REF: &str = "refs/tags/v1";
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let (_, remote) = fixture.diverge();
    fixture.remote.reference(TAG_REF, remote, true, FIXTURE_REFLOG).unwrap();
    for destination in [TAG_REF, "refs/Tags/v1", "refs/Heads/main"] {
        let request = PushRefspecRequest {
            expected_local_oid: None,
            remote_name: ORIGIN.to_string(),
            source_branch: MAIN_BRANCH.to_string(),
            destination_branch: destination.to_string(),
            expected_remote_oid: None,
            expected_address_digest: None,
            skip_lfs_push: false,
            no_verify: false,
            lfs_allowed: Vec::new(),
        };
        let error = push_refspec_with_checkpoint(
            repo_path(&fixture),
            &request,
            &CountingCredentialSource::default(),
            &|_| Ok(()),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err();
        if destination == TAG_REF {
            assert!(matches!(error, Error::PushRejected { .. }), "{error:?}");
        } else {
            assert!(matches!(error, Error::Validation { .. }), "{error:?}");
        }
    }
    assert_eq!(fixture.remote.refname_to_id(TAG_REF).unwrap(), remote);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
}

#[cfg(unix)]
#[test]
fn a_tag_push_sends_the_tag_object_and_reports_it_to_the_hook() {
    const SIGNED_MESSAGE: &str =
        "release\n-----BEGIN PGP SIGNATURE-----\n\niQ==\n-----END PGP SIGNATURE-----\n";
    const RECORD: &str = "#!/bin/sh\ncat > \"$PWD/hook-input\"\n";
    let fixture = BareRemoteFixture::new(ANNOTATED_TAG_FIXTURE);
    let local = &fixture.local;
    install_pre_push_hook(local, RECORD);
    let commit = local.find_object(advance_local(&fixture), None).unwrap();
    let annotate = |name: &str, target: &git2::Object<'_>, message: &str| {
        local.tag(name, target, &test_signature(), message, false).unwrap()
    };
    let annotated = annotate("annotated", &commit, ANNOTATED_TAG_MESSAGE);
    let signed = annotate("signed", &commit, SIGNED_MESSAGE);
    let inner = local.find_object(annotated, None).unwrap();
    let nested = annotate("nested", &inner, ANNOTATED_TAG_MESSAGE);
    let light = local.tag_lightweight("light", &commit, false).unwrap();
    let blob = local.blob(b"only the tag holds this").unwrap();
    let mut builder = local.treebuilder(None).unwrap();
    builder.insert("held", blob, 0o100644).unwrap();
    let tree = local.find_object(builder.write().unwrap(), None).unwrap();
    let treed = annotate("treed", &tree, ANNOTATED_TAG_MESSAGE);
    let push = |source: String, destination: String, expected: Option<Oid>| {
        let request = PushRefspecRequest {
            source_branch: source,
            destination_branch: destination,
            expected_remote_oid: expected.map(|oid| oid.to_string()),
            ..tag_push_refspec(ANNOTATED_TAG_NAME)
        };
        push_refspec_with_checkpoint(
            repo_path(&fixture),
            &request,
            &CountingCredentialSource::default(),
            &|_| Ok(()),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    };
    let zero = Oid::ZERO_SHA1.to_string();

    for (name, object) in [
        ("annotated", annotated),
        ("signed", signed),
        ("nested", nested),
        ("light", light),
        ("treed", treed),
    ] {
        let reference = format!("refs/tags/{name}");
        let outcome = push(reference.clone(), reference.clone(), None).unwrap();
        assert_eq!(outcome.local_oid, object.to_string(), "{name}");
        assert_eq!(fixture.remote.refname_to_id(&reference).unwrap(), object, "{name}");
        assert_eq!(
            fs::read_to_string(local.workdir().unwrap().join("hook-input")).unwrap(),
            format!("{reference} {object} {reference} {zero}\n")
        );
    }

    assert!(fixture.remote.find_blob(blob).is_ok());

    push(annotated.to_string(), "refs/tags/by-id".to_owned(), None).unwrap();
    assert_eq!(fixture.remote.refname_to_id("refs/tags/by-id").unwrap(), annotated);

    let reference = "refs/tags/bare".to_owned();
    local.reference(&reference, annotated, false, FIXTURE_REFLOG).unwrap();
    push(commit.id().to_string(), reference.clone(), None).unwrap();
    let error = push(reference.clone(), reference.clone(), None).unwrap_err();
    assert!(error.to_string().contains("without the tag"), "{error}");
    assert_eq!(fixture.remote.refname_to_id(&reference).unwrap(), commit.id());
    let error = push(reference.clone(), reference.clone(), Some(annotated));
    assert!(matches!(error, Err(Error::PushOverwriteRefused { .. })), "{error:?}");
    push(reference.clone(), reference.clone(), Some(commit.id())).unwrap();
    assert_eq!(fixture.remote.refname_to_id(&reference).unwrap(), annotated);

    let other = "refs/tags/signed".to_owned();
    let error = push("refs/tags/annotated".to_owned(), other.clone(), Some(signed));
    assert!(matches!(error, Err(Error::PushRejected { .. })), "{error:?}");
    assert_eq!(fixture.remote.refname_to_id(&other).unwrap(), signed);

    let base = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    for held in [base, signed] {
        fixture.remote.reference(STUDIO_TRACKING_REF, held, true, FIXTURE_REFLOG).unwrap();
        let error = push("refs/tags/annotated".to_owned(), STUDIO_TRACKING_REF.to_owned(), None);
        assert!(matches!(error, Err(Error::PushNonFastForward { .. })), "{error:?}");
        assert_eq!(fixture.remote.refname_to_id(STUDIO_TRACKING_REF).unwrap(), held);
    }
    push("refs/tags/annotated".to_owned(), STUDIO_TRACKING_REF.to_owned(), Some(signed)).unwrap();
    assert_eq!(fixture.remote.refname_to_id(STUDIO_TRACKING_REF).unwrap(), annotated);

    push("refs/tags/annotated".to_owned(), MAIN_BRANCH.to_owned(), None).unwrap();
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), commit.id());
    assert!(fixture.remote.find_reference(&format!("refs/tags/{MAIN_BRANCH}")).is_err());
}

#[test]
fn push_refspec_refuses_an_empty_source_against_a_full_ref_destination() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let request = PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_string(),
        source_branch: String::new(),
        destination_branch: STUDIO_TRACKING_REF.to_string(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    };
    let source = CountingCredentialSource::default();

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

    let result = with_repository_binding(&checkout, &metadata, || {
        list_remote_url_views_pinned(&directory).map(|views| views.effective)
    });
    assert!(matches!(
        result,
        Err(Error::RepositoryMetadataChanged { role: "Git directory", path })
            if path == checkout.join(".git")
    ));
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

    let result = with_repository_binding(&checkout, &metadata, || {
        list_remote_url_views_pinned(&directory).map(|views| views.effective)
    });
    assert!(matches!(
        result,
        Err(Error::RepositoryPathUnavailable { path }) if path == gitdir
    ));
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
fn an_instead_of_chain_rewrites_only_once_like_git() {
    const CHAINED_INSTEAD_OF_FIXTURE: &str = "remotes-instead-of-chain";
    const CONFIGURED_URL: &str = "chain-a://chain/project.git";
    const FIRST_REWRITE: &str = "chain-a://chain";
    const SECOND_REWRITE: &str = "rewritten-b://chain";
    const EXPECTED_URL: &str = "rewritten-b://chain/project.git";

    let fixture = BareRemoteFixture::new(CHAINED_INSTEAD_OF_FIXTURE);
    fixture.local.remote_set_url(ORIGIN, CONFIGURED_URL).unwrap();
    let mut config = fixture.local.config().unwrap();
    config.set_str(&format!("url.{SECOND_REWRITE}.insteadOf"), FIRST_REWRITE).unwrap();
    config.set_str("url.rewritten-c://chain.insteadOf", SECOND_REWRITE).unwrap();

    let entries = list_remotes(repo_path(&fixture)).unwrap();

    let origin = entries.iter().find(|entry| entry.name == ORIGIN).unwrap();
    assert_eq!(origin.sanitized_url, EXPECTED_URL);
}

#[test]
fn fetch_updates_the_tracking_ref_and_reports_the_move() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    let before = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let advanced = fixture.advance_remote();
    assert_ne!(advanced, before);
    let source = CountingCredentialSource::default();
    let outcome = source.fetch(&fixture, &fetch_request()).unwrap();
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
fn successful_push_updates_tracking_ref_and_branch_list() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let initial = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let local = advance_local(&fixture);
    assert_ne!(local, initial);
    let before =
        git_engine::list_branches_with_checkpoint(repo_path(&fixture), &|| Ok(())).unwrap();
    let branch = before.iter().find(|branch| branch.full_name == MAIN_REF).unwrap();
    assert_eq!(branch.ahead, 1);

    CountingCredentialSource::default().push(&fixture).unwrap();

    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), local);
    let after = git_engine::list_branches_with_checkpoint(repo_path(&fixture), &|| Ok(())).unwrap();
    let branch = after.iter().find(|branch| branch.full_name == MAIN_REF).unwrap();
    assert_eq!(branch.ahead, 0);
    assert_eq!(branch.behind, 0);
    let tracking = after.iter().find(|branch| branch.full_name == TRACKING_REF).unwrap();
    assert_eq!(tracking.target_sha, local.to_string());
}

#[test]
fn rejected_push_preserves_tracking_ref() {
    let fixture = BareRemoteFixture::new(REFUSAL_FIXTURE);
    let tracking = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    fixture.diverge();
    let request = PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_string(),
        source_branch: MAIN_BRANCH.to_string(),
        destination_branch: MAIN_BRANCH.to_string(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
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
fn push_checkpoint_fences_before_remote_ref_publication() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let before = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    let local = advance_local(&fixture);
    let source = CountingCredentialSource::default();
    let phases = std::sync::Mutex::new(Vec::new());
    let error = push_branch_with_checkpoint(
        repo_path(&fixture),
        &push_request(),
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
fn diverged_push_is_refused_as_non_fast_forward() {
    let fixture = BareRemoteFixture::new(REFUSAL_FIXTURE);
    let (local, remote) = fixture.diverge();
    assert_ne!(local, remote);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
    let source = CountingCredentialSource::default();
    let error = source.push(&fixture).expect_err("non-fast-forward push must be refused");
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
fn an_expected_tip_overwrites_a_diverged_remote_branch() {
    let fixture = BareRemoteFixture::new(FORCE_FIXTURE);
    let (local, remote) = fixture.diverge();
    assert_ne!(local, remote);
    let outcome = overwrite(&fixture, &overwrite_request(remote)).unwrap();
    assert_eq!(outcome.advertised_remote_oid, Some(remote.to_string()));
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
}

#[test]
fn malformed_remote_and_ref_names_are_rejected_before_any_transport() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let source = CountingCredentialSource::default();
    let path = repo_path(&fixture);
    let mut rejected = Vec::new();

    for (name, remote, refspecs) in [
        ("invalid remote name", INVALID_REMOTE_NAME, vec![FETCH_REFSPEC.into()]),
        ("missing refspec", ORIGIN, Vec::new()),
        ("invalid refspec", ORIGIN, vec![INVALID_REFSPEC.into()]),
    ] {
        let request = FetchRequest { remote_name: remote.into(), refspecs, ..fetch_request() };
        let error = source.fetch(&fixture, &request).expect_err(name);
        assert!(matches!(error, Error::Validation { .. }), "{name}: {error}");
        rejected.push(error);
    }
    for (name, remote, branch) in [
        ("invalid branch name", ORIGIN, INVALID_BRANCH_NAME),
        ("invalid push remote name", INVALID_REMOTE_NAME, MAIN_BRANCH),
    ] {
        let request = PushRequest {
            remote_name: remote.into(),
            branch_name: branch.into(),
            lfs_allowed: Vec::new(),
        };
        let error =
            push_branch(path, &request, &source, git_engine::GitEnvironmentPolicy::ScrubInherited)
                .expect_err(name);
        assert!(matches!(error, Error::Validation { .. }), "{name}: {error}");
        rejected.push(error);
    }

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
fn branch_push_ignores_a_same_named_local_tag() {
    let fixture = BareRemoteFixture::new(AMBIGUOUS_SOURCE_FIXTURE);
    let commit =
        fixture.local.find_commit(fixture.local.head().unwrap().target().unwrap()).unwrap();
    fixture.local.tag_lightweight(MAIN_BRANCH, commit.as_object(), false).unwrap();
    let local = advance_local(&fixture);
    let source = CountingCredentialSource::default();

    let outcome = source.push(&fixture).unwrap();
    assert_eq!(outcome.branch_name, MAIN_BRANCH);
    assert_eq!(outcome.local_oid, local.to_string());
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), local);
    assert!(fixture.remote.find_reference(&format!("refs/tags/{MAIN_BRANCH}")).is_err());
    assert_eq!(source.requests(), NO_CREDENTIAL_REQUESTS);
}

fn tag_push_refspec(tag_name: &str) -> PushRefspecRequest {
    PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.to_string(),
        source_branch: tag_name.to_string(),
        destination_branch: tag_name.to_string(),
        expected_remote_oid: None,
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    }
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
fn a_remote_url_with_userinfo_never_reaches_an_error_message() {
    let fixture = BareRemoteFixture::new(USERINFO_FIXTURE);
    configure_upstream(&fixture, UNRESOLVABLE_FILE_URL);
    let source = CountingCredentialSource::default();
    let mut request = fetch_request();
    request.remote_name = UPSTREAM.to_string();
    let error =
        source.fetch(&fixture, &request).expect_err("an unresolvable filesystem remote must fail");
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
    let error = source
        .fetch(&fixture, &request)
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
fn an_automatic_fetch_refuses_an_unsafe_refspec() {
    let fixture = BareRemoteFixture::new("remotes-automatic-unsafe-refspec");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let mut request = fetch_request();
    request.refspecs = vec![LOCAL_DESTINATION_REFSPEC.to_string()];
    let outcome = fetch_remote(
        repo_path(&fixture),
        &request,
        &UnattendedSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(
        outcome,
        Err(Error::AutomaticFetchRefused {
            reason: AutomaticFetchRefusal::UnsafeRefspec,
            ref remote_name,
        }) if remote_name == ORIGIN
    ));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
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
        let outcome = source.push(&fixture).unwrap();
        assert_eq!(outcome.advertised_remote_oid, None);
        assert_eq!(outcome.remote_oid, local.to_string());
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

const FETCH_CONFIG_REPETITIONS: usize = 8_000;

const FETCH_CONFIG_OUTPUT_LIMIT_BYTES: usize = 256 * 1024;

fn overwrite_request(tip: Oid) -> PushRefspecRequest {
    PushRefspecRequest {
        expected_local_oid: None,
        remote_name: ORIGIN.into(),
        source_branch: MAIN_BRANCH.into(),
        destination_branch: MAIN_BRANCH.into(),
        expected_remote_oid: Some(tip.to_string()),
        expected_address_digest: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    }
}

fn overwrite(fixture: &BareRemoteFixture, request: &PushRefspecRequest) -> Result<PushOutcome> {
    push_refspec_with_checkpoint(
        repo_path(fixture),
        request,
        &CountingCredentialSource::default(),
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

fn rejection_read(fixture: &BareRemoteFixture, request: &PushRefspecRequest) -> RejectedPush {
    git_engine::rejected_push(
        repo_path(fixture),
        request,
        git_engine::PUSH_LOSS_LIST_LIMIT,
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
}

#[test]
fn remote_move_after_read_preserves_the_new_tip() {
    let fixture = BareRemoteFixture::new("overwrite-moved");
    let (_, tip) = fixture.diverge();
    let mut request = overwrite_request(tip);
    request.destination_branch = "feature".into();
    fixture.remote.reference("refs/heads/feature", tip, true, FIXTURE_REFLOG).unwrap();
    let read = rejection_read(&fixture, &request);
    request.expected_remote_oid = read.remote_oid;
    let moved = fixture.advance_remote();
    fixture.remote.reference("refs/heads/feature", moved, true, FIXTURE_REFLOG).unwrap();
    assert_ne!(tip, moved);
    assert!(matches!(overwrite(&fixture, &request), Err(Error::PushOverwriteRefused {
        observed_remote_oid: Some(oid), ..
    }) if oid == moved.to_string()));
    assert_eq!(fixture.remote.refname_to_id("refs/heads/feature").unwrap(), moved);
}

#[test]
fn the_same_change_with_other_white_space_from_someone_else_is_lost() {
    let fixture = BareRemoteFixture::new("overwrite-white-space");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let foreign = fixture.advance_remote();
    let root = fixture.local.workdir().unwrap();
    let content = common::bare_remote::REMOTE_CONTENT.replace('\n', "  \n");
    write_file(root, TRACKED_FILE, &content);
    test_support::stage(&fixture.local, TRACKED_FILE);
    commit_all(&fixture.local, "own", Some(base));
    let read = rejection_read(&fixture, &overwrite_request(foreign));
    let RemoteCommitLoss::Known { commits, lost_total, .. } = read.comparison else {
        panic!("unknown comparison")
    };
    assert_eq!(lost_total, 1);
    assert!(commits[0].would_be_lost && commits[0].oid == foreign.to_string());
}

#[test]
fn an_own_amended_commit_is_not_lost() {
    let fixture = BareRemoteFixture::new("overwrite-own-amend");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let old = advance_local(&fixture);
    CountingCredentialSource::default().push(&fixture).unwrap();
    fixture.local.reference(MAIN_REF, base, true, FIXTURE_REFLOG).unwrap();
    commit_all(&fixture.local, "amended", Some(base));
    let read = rejection_read(&fixture, &overwrite_request(old));
    let RemoteCommitLoss::Known { commits, total, lost_total } = read.comparison else {
        panic!("unknown comparison")
    };
    assert_eq!((commits.len(), total, lost_total), (1, 1, 0));
}

#[test]
fn foreign_remote_commit_is_listed_as_lost() {
    let fixture = BareRemoteFixture::new("overwrite-foreign");
    let (_, tip) = fixture.diverge();
    let read = rejection_read(&fixture, &overwrite_request(tip));
    assert_eq!(read.remote_oid, Some(tip.to_string()));
    let RemoteCommitLoss::Known { commits, total, lost_total } = read.comparison else {
        panic!("unknown comparison")
    };
    assert!(total > 0);
    assert_eq!(commits.len(), total);
    assert_eq!(lost_total, 1);
    assert!(commits.iter().any(|commit| commit.oid == tip.to_string() && commit.would_be_lost));
}

#[test]
fn overwrite_refuses_a_local_tip_moved_after_the_comparison() {
    let fixture = BareRemoteFixture::new("overwrite-local-moved");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let (_, tip) = fixture.diverge();
    let mut request = overwrite_request(tip);
    let report = rejection_read(&fixture, &request);
    request.expected_remote_oid = report.remote_oid;
    request.expected_local_oid = Some(report.local_oid.clone());
    fixture.local.reference(MAIN_REF, base, true, FIXTURE_REFLOG).unwrap();
    assert_ne!(base.to_string(), report.local_oid);
    assert!(
        matches!(overwrite(&fixture, &request), Err(Error::Stack { reason: StackRejection::ExpectedTipMismatch { expected_oid, observed_oid, .. } }) if expected_oid == report.local_oid && observed_oid == base.to_string())
    );
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), tip);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), base);
    let pinned = Oid::from_str(&report.local_oid).unwrap();
    fixture.local.reference(MAIN_REF, pinned, true, FIXTURE_REFLOG).unwrap();
    let outcome = overwrite(&fixture, &request).unwrap();
    assert_eq!(outcome.local_oid, report.local_oid);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), pinned);
}

#[test]
fn a_relative_remote_resolves_against_the_repository_like_git() {
    let fixture = BareRemoteFixture::new(RELATIVE_FIXTURE);
    let name = fixture.remote.path().file_name().unwrap().to_str().unwrap();
    let url = format!("../{name}");
    let local = fixture.local.workdir().unwrap();
    test_support::git(local, &["remote", "set-url", ORIGIN, &url]);
    let linked = fixture.root().join(LINKED_REMOTE_WORKTREE);
    test_support::git(local, &["worktree", "add", "--detach", linked.to_str().unwrap()]);
    let colon = fixture.root().join(COLON_REMOTE_WORKTREE);
    test_support::git(local, &["worktree", "add", "--detach", colon.to_str().unwrap()]);
    let bare = fixture.root().join(RELATIVE_BARE_CLONE);
    test_support::git(fixture.root(), &["clone", "--bare", name, RELATIVE_BARE_CLONE]);
    test_support::git(&bare, &["remote", "set-url", ORIGIN, &url]);
    let tip = fixture.advance_remote().to_string();
    let source = CountingCredentialSource::default();

    for repository in [bare.as_path(), local, linked.as_path(), colon.as_path()] {
        test_support::git(local, &["update-ref", TRACKING_REF, MAIN_REF]);
        fetch_remote(
            repository.to_str().unwrap(),
            &fetch_request(),
            &source,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert_eq!(test_support::git(repository, &["rev-parse", TRACKING_REF]), tip);
        assert_eq!(test_support::git(repository, &["remote", "get-url", ORIGIN]), url);
        let fetch_head = test_support::git(repository, &["rev-parse", "--git-path", "FETCH_HEAD"]);
        let recorded = fs::read_to_string(repository.join(fetch_head)).unwrap();
        assert!(recorded.contains(&format!("of {url}")), "{recorded}");
    }
    test_support::git(local, &["reset", "--hard", TRACKING_REF]);
    assert_eq!(test_support::git(local, &["rev-parse", "HEAD"]), tip);
    advance_local(&fixture);
    let pushed = source.push(&fixture).unwrap();
    assert_eq!(test_support::git(local, &["ls-remote", ORIGIN, MAIN_REF]), {
        format!("{}\t{MAIN_REF}", pushed.local_oid)
    });
}

// see NGG-4248
#[test]
fn a_remote_named_like_the_start_of_another_is_told_apart() {
    let (directory, repository) = test_support::repository();
    let path = directory.path().to_str().unwrap();
    let policy = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let codes = [
        git_engine::add_remote(path, "team.fork", "https://example.test/fork").unwrap(),
        git_engine::remove_remote(path, "team", policy).unwrap(),
        git_engine::add_remote(path, "team", "https://example.test/team").unwrap(),
        git_engine::add_remote(path, "team", "https://example.test/again").unwrap(),
        git_engine::remove_remote(path, "team", policy).unwrap(),
    ]
    .map(|outcome| outcome.exit_code);
    assert_eq!(codes, [0, 2, 0, 3, 0]);
    let config = repository.config().unwrap().snapshot().unwrap();
    assert_eq!(config.get_str("remote.team.fork.url").unwrap(), "https://example.test/fork");
    assert!(config.get_str("remote.team.url").is_err());
}

#[test]
fn a_fetch_into_private_refs_leaves_the_tracking_branches_alone() {
    let fixture = BareRemoteFixture::new("remotes-private-fetch");
    let local = fixture.local.workdir().unwrap();
    test_support::git(local, &["update-ref", TRACKING_REF, MAIN_REF]);
    let before = test_support::git(local, &["rev-parse", TRACKING_REF]);
    let tip = fixture.advance_remote().to_string();
    assert_ne!(before, tip);
    let destination = git_engine::review_branch_ref(ORIGIN, "7-source");
    fetch_remote(
        repo_path(&fixture),
        &FetchRequest { refspecs: vec![format!("+{MAIN_REF}:{destination}")], ..fetch_request() },
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(test_support::git(local, &["rev-parse", &destination]), tip);
    assert_eq!(test_support::git(local, &["rev-parse", TRACKING_REF]), before);
    assert!(git_engine::is_own_commit(repo_path(&fixture), &tip).unwrap());
    test_support::git(local, &["update-ref", "-d", &destination]);
    assert!(!git_engine::is_own_commit(repo_path(&fixture), &tip).unwrap());
}

#[test]
fn a_private_fetch_applies_a_rule_that_matches_its_own_result_once() {
    let fixture = BareRemoteFixture::new("remotes-private-instead-of");
    let local = fixture.local.workdir().unwrap();
    let root = fixture.root().to_str().unwrap();
    let written = BARE_DIRECTORY.strip_suffix(".git").unwrap();
    let rule = format!("url.{root}/{written}.insteadOf");
    test_support::git(local, &["config", &rule, &format!("{root}/")]);
    test_support::git(local, &["config", "remote.origin.url", &format!("{root}/.git")]);
    let tip = fixture.advance_remote().to_string();
    let destination = git_engine::review_branch_ref(ORIGIN, "7-source");
    fetch_remote(
        repo_path(&fixture),
        &FetchRequest { refspecs: vec![format!("+{MAIN_REF}:{destination}")], ..fetch_request() },
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(test_support::git(local, &["rev-parse", &destination]), tip);
}

#[test]
fn a_push_applies_a_push_rule_that_matches_its_own_result_once() {
    let fixture = BareRemoteFixture::new("remotes-push-instead-of");
    let local = fixture.local.workdir().unwrap();
    let root = fixture.root().to_str().unwrap();
    let written = BARE_DIRECTORY.strip_suffix(".git").unwrap();
    let rule = format!("url.{root}/{written}.pushInsteadOf");
    test_support::git(local, &["config", &rule, &format!("{root}/")]);
    test_support::git(local, &["config", "remote.origin.url", &format!("{root}/.git")]);
    write_file(local, TRACKED_FILE, LOCAL_CONTENT);
    test_support::stage(&fixture.local, TRACKED_FILE);
    let parent = fixture.local.head().unwrap().target().unwrap();
    let tip = commit_all(&fixture.local, LOCAL_MESSAGE, Some(parent));
    push_branch(
        repo_path(&fixture),
        &push_request(),
        &CountingCredentialSource::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), tip);
}

const RENAME_FIXTURE_NO_NEWLINE: &str = "remotes-rename-no-newline";
const RENAME_FIXTURE_CASE_QUOTED: &str = "remotes-rename-case-quoted";
const RENAME_OLD_REMOTE: &str = "origin";
const RENAME_NEW_REMOTE: &str = "upstream";
const RENAME_SOURCE_FETCH_REFSPEC: &str = "+refs/heads/*:refs/remotes/origin/*";
const RENAME_RELOCATED_FETCH_REFSPEC: &str = "+refs/heads/*:refs/remotes/upstream/*";
const RENAME_SOURCE_URL: &str = "https://example.test/repo.git";

// NGG-4248 F6(a): a remote section ending the config file with no final
// newline must not merge the relocated fetch line onto the url line.
#[test]
fn remote_rename_adds_a_missing_newline_before_relocating_fetch() {
    let fixture = common::init_repo(RENAME_FIXTURE_NO_NEWLINE);
    let config_path = fixture.repo.path().join("config");
    let mut config = fs::OpenOptions::new().append(true).open(&config_path).unwrap();
    config
        .write_all(
            format!(
                "\n[remote \"{RENAME_OLD_REMOTE}\"]\n\tfetch = {RENAME_SOURCE_FETCH_REFSPEC}\n\turl = {RENAME_SOURCE_URL}"
            )
            .as_bytes(),
        )
        .unwrap();
    git_engine::rename_remote(
        fixture.path(),
        RENAME_OLD_REMOTE,
        RENAME_NEW_REMOTE,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let config = git2::Config::open(&config_path).unwrap();
    assert_eq!(
        config.get_string(&format!("remote.{RENAME_NEW_REMOTE}.url")).unwrap(),
        RENAME_SOURCE_URL,
        "the url value must stay intact when the file had no trailing newline"
    );
    assert_eq!(
        config.get_string(&format!("remote.{RENAME_NEW_REMOTE}.fetch")).unwrap(),
        RENAME_RELOCATED_FETCH_REFSPEC,
    );
}

// NGG-4248 F6(b): git parses a differently cased key and a quoted,
// commented value; the rename must match the same way, not the raw text.
#[test]
fn remote_rename_matches_a_quoted_commented_differently_cased_fetch_key() {
    let fixture = common::init_repo(RENAME_FIXTURE_CASE_QUOTED);
    let config_path = fixture.repo.path().join("config");
    let mut config = fs::OpenOptions::new().append(true).open(&config_path).unwrap();
    config
        .write_all(
            format!(
                "\n[remote \"{RENAME_OLD_REMOTE}\"]\n\turl = {RENAME_SOURCE_URL}\n\tFetch = \"{RENAME_SOURCE_FETCH_REFSPEC}\" ; mirrors {RENAME_OLD_REMOTE}\n"
            )
            .as_bytes(),
        )
        .unwrap();
    git_engine::rename_remote(
        fixture.path(),
        RENAME_OLD_REMOTE,
        RENAME_NEW_REMOTE,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let config = git2::Config::open(&config_path).unwrap();
    assert_eq!(
        config.get_string(&format!("remote.{RENAME_NEW_REMOTE}.fetch")).unwrap(),
        RENAME_RELOCATED_FETCH_REFSPEC,
    );
}

#[test]
fn a_tag_at_a_file_remote_is_found_and_deleted_there_only_at_the_seen_oid() {
    let fixture = BareRemoteFixture::new(DELETE_FIXTURE);
    let remote_path = fixture.remote.path().to_str().unwrap();
    fixture.local.remote_set_url(ORIGIN, &format!("file://{remote_path}")).unwrap();
    let head = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference("refs/tags/v1", head, true, "tag").unwrap();
    let source = CountingCredentialSource::default();
    let tip = git_engine::remote_tip(
        repo_path(&fixture),
        ORIGIN,
        "refs/tags/v1",
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("the remote holds the tag");
    assert_eq!(tip, head.to_string());
    let request = DeleteRemoteBranchRequest {
        remote_name: ORIGIN.to_string(),
        branch_name: "refs/tags/v1".to_string(),
        expected_remote_oid: Some(tip),
    };
    delete_remote_branch(
        repo_path(&fixture),
        &request,
        &source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("the tag must be deleted at the remote");
    assert!(fixture.remote.find_reference("refs/tags/v1").is_err());
}

fn shallow_at(source: &git2::Repository, cut: Oid) -> (tempfile::TempDir, git2::Repository) {
    let (directory, local) = test_support::repository();
    let tree = source.find_commit(cut).unwrap().tree().unwrap();
    for oid in [cut, tree.id(), tree.get_name("a").unwrap().id()] {
        let odb = source.odb().unwrap();
        let object = odb.read(oid).unwrap();
        local.odb().unwrap().write(object.kind(), object.data()).unwrap();
    }
    local.reference(TRACKING_REF, cut, true, FIXTURE_REFLOG).unwrap();
    std::fs::write(local.commondir().join("shallow"), format!("{cut}\n")).unwrap();
    let url = format!("file://{}", source.workdir().unwrap().display());
    local.remote(ORIGIN, &url).unwrap();
    (directory, local)
}

#[test]
fn a_shallow_repository_stays_shallow_until_the_full_history_is_asked() {
    let (_source_directory, source) = test_support::repository();
    let branch = Some(MAIN_REF);
    let first = test_support::commit_blobs(&source, branch, None, &[("a", "one")], "one");
    let cut = test_support::commit_blobs(&source, branch, Some(first), &[("a", "two")], "two");
    let (directory, _local) = shallow_at(&source, cut);
    let tip = test_support::commit_blobs(&source, branch, Some(cut), &[("a", "three")], "three");
    let path = directory.path().to_str().unwrap();
    let credentials = CountingCredentialSource::default();
    let environment = git_engine::GitEnvironmentPolicy::HonourCaller;

    fetch_remote(path, &fetch_request(), &credentials, environment).unwrap();

    assert_eq!(git_engine::history_cut(path).unwrap(), [cut.to_string()]);
    let reopened = git2::Repository::open(path).unwrap();
    assert!(reopened.find_commit(tip).is_ok() && reopened.find_commit(first).is_err());

    git_engine::unshallow_remote(
        path,
        &fetch_request(),
        &credentials,
        &|| false,
        &|_| Ok(()),
        environment,
    )
    .unwrap();

    assert!(git_engine::history_cut(path).unwrap().is_empty());
    let reopened = git2::Repository::open(path).unwrap();
    assert_eq!(reopened.merge_base(tip, first).unwrap(), first);
}

#[test]
fn a_local_fetch_brings_the_history_of_a_topic_older_than_the_cut() {
    let (source_directory, source) = test_support::repository();
    let branch = Some(MAIN_REF);
    let first = test_support::commit_blobs(&source, branch, None, &[("a", "one")], "one");
    let cut = test_support::commit_blobs(&source, branch, Some(first), &[("a", "two")], "two");
    let (directory, _local) = shallow_at(&source, cut);
    let topic = test_support::commit_blobs(&source, None, Some(first), &[("b", "topic")], "topic");
    let parents = [&source.find_commit(cut).unwrap(), &source.find_commit(topic).unwrap()];
    let signature = test_signature();
    let tree = parents[0].tree().unwrap();
    let merge = source.commit(branch, &signature, &signature, "merge", &tree, &parents).unwrap();
    let written = test_support::git_command(source_directory.path())
        .args(["commit-graph", "write", "--reachable"])
        .status()
        .unwrap();
    assert!(written.success() && source.path().join("objects/info/commit-graph").exists());
    let path = directory.path().to_str().unwrap();
    let credentials = CountingCredentialSource::default();
    let environment = git_engine::GitEnvironmentPolicy::HonourCaller;

    fetch_remote(path, &fetch_request(), &credentials, environment).unwrap();

    assert_eq!(git_engine::history_cut(path).unwrap(), [cut.to_string()]);
    let reopened = git2::Repository::open(path).unwrap();
    assert!([merge, topic, first].iter().all(|oid| reopened.find_commit(*oid).is_ok()));
}

#[test]
fn a_shallow_clone_does_not_count_the_lost_commits_short() {
    let fixture = BareRemoteFixture::new("overwrite-shallow");
    let (_, tip) = fixture.diverge();
    rejection_read(&fixture, &overwrite_request(tip));
    std::fs::write(fixture.local.path().join("shallow"), format!("{tip}\n")).unwrap();
    let read = rejection_read(&fixture, &overwrite_request(tip));
    assert_eq!(read.comparison, RemoteCommitLoss::Cut { at_least: 1 });
}

#[test]
fn counting_lost_commits_stops_one_past_the_limit() {
    let fixture = BareRemoteFixture::new("overwrite-count-limit");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let signature = git2::Signature::now("Other", "other@example.test").unwrap();
    let tree = fixture.remote.find_commit(base).unwrap().tree().unwrap();
    let mut tip = base;
    for _ in 0..git_engine::PUSH_LOSS_MAX_COMMITS + 2 {
        let parent = fixture.remote.find_commit(tip).unwrap();
        tip = fixture
            .remote
            .commit(None, &signature, &signature, "remote", &tree, &[&parent])
            .unwrap();
    }
    fixture.remote.reference(MAIN_REF, tip, true, FIXTURE_REFLOG).unwrap();
    let read = rejection_read(&fixture, &overwrite_request(tip));
    let RemoteCommitLoss::Known { commits, total, lost_total } = read.comparison else {
        panic!("unknown comparison")
    };
    let past = git_engine::PUSH_LOSS_MAX_COMMITS + 1;
    assert_eq!((commits.len(), total, lost_total), (git_engine::PUSH_LOSS_LIST_LIMIT, past, past));
}
