use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, CredentialRequest,
    CredentialSource, GitCredential, LOCAL_PULL_REQUEST_REF_PREFIX, ListLocalPullRequestsOutcome,
    LocalPullRequest, LocalPullRequestCorruption, LocalPullRequestCreateRefusal,
    LocalPullRequestId, LocalPullRequestReadRefusal, OpenLocalPullRequestOutcome, PushRequest,
    advance_local_pull_request_head, create_local_pull_request, lease_push_submission_layer,
    list_local_pull_requests, open_local_pull_request, open_local_pull_request_revision,
};
use git2::{Oid, Repository, Signature, Time};
use shared_errors::{Error, Result};
use shared_types::{StackSubmissionLayer, StackSubmissionRemoteTip};
use tempfile::TempDir;

#[cfg(unix)]
use crate::common::script_fixture;

const BASE_REF: &str = "refs/heads/base";
const HEAD_REF: &str = "refs/heads/head";
const MAIN_REF: &str = "refs/heads/main";
const METADATA_AUTHOR: &str = "GitVane";
const METADATA_EMAIL: &str = "local-pr@gitvane.invalid";
const METADATA_MESSAGE: &str = "GitVane Local PR metadata";
const METADATA_REFLOG: &str = "test local pr metadata";
const FILE_NAME: &str = "fixture.txt";
const FILE_MODE: i32 = 0o100644;
const MANIFEST_NAME: &str = "manifest.json";
const ID: &str = "review-1";
const TITLE: &str = "Review one";

struct Fixture {
    _directory: TempDir,
    repository: Repository,
    path: PathBuf,
    base: Oid,
    head: Oid,
}

impl Fixture {
    fn working(divergent: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).unwrap();
        let root = commit(&repository, Some("refs/heads/root"), &[], "root\n", "root");
        let base = commit(&repository, Some(BASE_REF), &[root], "base\n", "base");
        let parent = if divergent { root } else { base };
        let head = commit(&repository, Some(HEAD_REF), &[parent], "head\n", "head");
        repository.set_head(HEAD_REF).unwrap();
        Self { _directory: directory, repository, path, base, head }
    }

    fn path(&self) -> &str {
        self.path.to_str().unwrap()
    }

    fn create(&self, id: &str) -> LocalPullRequest {
        created(create_local_pull_request(
            self.path(),
            &create_request(id, self.base, self.head),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ))
    }
}

struct RefusingCredentials;

impl CredentialSource for RefusingCredentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

fn signature() -> Signature<'static> {
    Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).unwrap()
}

fn metadata_signature() -> Signature<'static> {
    Signature::new(METADATA_AUTHOR, METADATA_EMAIL, &Time::new(0, 0)).unwrap()
}

fn commit(
    repository: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    content: &str,
    message: &str,
) -> Oid {
    let blob = repository.blob(content.as_bytes()).unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert(FILE_NAME, blob, FILE_MODE).unwrap();
    let tree_oid = builder.write().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let parent_commits: Vec<_> =
        parents.iter().map(|oid| repository.find_commit(*oid).unwrap()).collect();
    let parent_refs: Vec<_> = parent_commits.iter().collect();
    let signature = signature();
    repository.commit(reference, &signature, &signature, message, &tree, &parent_refs).unwrap()
}

fn create_request(id: &str, base: Oid, head: Oid) -> CreateLocalPullRequestRequest {
    CreateLocalPullRequestRequest {
        id: LocalPullRequestId::parse(id).unwrap(),
        title: TITLE.to_string(),
        base: base.to_string(),
        head: head.to_string(),
    }
}

fn created(result: Result<CreateLocalPullRequestOutcome>) -> LocalPullRequest {
    match result.unwrap() {
        CreateLocalPullRequestOutcome::Created(record) => record,
        other => panic!("expected created local pull request, got {other:?}"),
    }
}

fn opened(path: &str, id: &str) -> LocalPullRequest {
    let id = LocalPullRequestId::parse(id).unwrap();
    match open_local_pull_request(path, &id).unwrap() {
        OpenLocalPullRequestOutcome::Found(record) => record,
        other => panic!("expected open local pull request, got {other:?}"),
    }
}

fn advanced(path: &str, id: &str, expected: &str, head: Oid) -> LocalPullRequest {
    let request = AdvanceLocalPullRequestHeadRequest {
        id: LocalPullRequestId::parse(id).unwrap(),
        expected_revision_oid: expected.to_string(),
        head: head.to_string(),
    };
    match advance_local_pull_request_head(
        path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
    {
        AdvanceLocalPullRequestHeadOutcome::Advanced(record) => record,
        other => panic!("expected advanced local pull request, got {other:?}"),
    }
}

fn local_ref(id: &str) -> String {
    format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{id}")
}

fn manifest_bytes(
    id: &str,
    title: &str,
    state: &str,
    base: Oid,
    head: Oid,
    revision: u64,
    schema: u32,
) -> Vec<u8> {
    format!(
        "{{\"schema_version\":{schema},\"id\":\"{id}\",\"title\":\"{title}\",\"state\":\"{state}\",\"base_oid\":\"{base}\",\"head_oid\":\"{head}\",\"revision\":{revision}}}"
    )
    .into_bytes()
}

fn raw_metadata(
    repository: &Repository,
    manifest: &[u8],
    parents: &[Oid],
    extra_entry: bool,
    mode: i32,
    message: &str,
) -> Oid {
    let blob = repository.blob(manifest).unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert(MANIFEST_NAME, blob, mode).unwrap();
    if extra_entry {
        builder.insert("extra", blob, FILE_MODE).unwrap();
    }
    let tree_oid = builder.write().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let parent_commits: Vec<_> =
        parents.iter().map(|oid| repository.find_commit(*oid).unwrap()).collect();
    let parent_refs: Vec<_> = parent_commits.iter().collect();
    let signature = metadata_signature();
    repository.commit(None, &signature, &signature, message, &tree, &parent_refs).unwrap()
}

fn replace_local_ref(repository: &Repository, id: &str, oid: Oid) {
    repository.reference(&local_ref(id), oid, true, METADATA_REFLOG).unwrap();
}

fn metadata_tree_and_manifest(repository: &Repository, oid: Oid) -> (Oid, Oid, Vec<u8>) {
    let metadata = repository.find_commit(oid).unwrap();
    let tree = metadata.tree().unwrap();
    let entry = tree.get_name(MANIFEST_NAME).unwrap();
    let blob = repository.find_blob(entry.id()).unwrap();
    (tree.id(), blob.id(), blob.content().to_vec())
}

#[cfg(unix)]
fn advance_candidate_oid(base: Oid, head: Oid, expected: &str) -> Oid {
    let manifest = manifest_bytes(ID, TITLE, "open", base, head, 1, 3);
    let blob = Oid::hash_object(git2::ObjectType::Blob, &manifest).unwrap();
    let mut tree = b"100644 manifest.json\0".to_vec();
    tree.extend_from_slice(blob.as_bytes());
    let tree = Oid::hash_object(git2::ObjectType::Tree, &tree).unwrap();
    let commit = format!(
        "tree {tree}\nparent {expected}\nparent {base}\nparent {head}\nauthor {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\ncommitter {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\n\n{METADATA_MESSAGE}"
    );
    Oid::hash_object(git2::ObjectType::Commit, commit.as_bytes()).unwrap()
}

#[cfg(unix)]
#[test]
fn concurrent_head_advances_have_exactly_one_winner() {
    use std::io::{Read, Write};

    const FIFO_PERMISSIONS: libc::mode_t = 0o600;
    let fixture = Fixture::working(false);
    let initial = fixture.create(ID);
    let head_a = commit(&fixture.repository, Some("refs/heads/a"), &[fixture.head], "a\n", "a");
    let head_b = commit(&fixture.repository, Some("refs/heads/b"), &[fixture.head], "b\n", "b");
    let candidate_a = advance_candidate_oid(fixture.base, head_a, &initial.revision_oid);
    let candidate_b = advance_candidate_oid(fixture.base, head_b, &initial.revision_oid);
    assert!(!fixture.repository.odb().unwrap().exists(candidate_a));
    assert!(!fixture.repository.odb().unwrap().exists(candidate_b));
    let ready = fixture._directory.path().join("advance-ready");
    let release = fixture._directory.path().join("advance-release");
    for path in [&ready, &release] {
        let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
    }
    let hooks = fixture.repository.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    fixture
        .repository
        .config()
        .unwrap()
        .set_str("core.hooksPath", hooks.to_str().unwrap())
        .unwrap();
    script_fixture::write_executable(
        &hooks.join("reference-transaction"),
        &format!(
            "if test \"$1\" = prepared; then\n  printf r > '{}'\n  read release < '{}'\nfi\nexit 0\n",
            ready.display(),
            release.display(),
        ),
    );
    let path = fixture.path.clone();
    let expected = initial.revision_oid.clone();
    let first = std::thread::spawn(move || {
        advance_local_pull_request_head(
            path.to_str().unwrap(),
            &AdvanceLocalPullRequestHeadRequest {
                id: LocalPullRequestId::parse(ID).unwrap(),
                expected_revision_oid: expected,
                head: head_a.to_string(),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap()
    });
    std::fs::File::open(&ready).unwrap().read_exact(&mut [0]).unwrap();
    let second = advance_local_pull_request_head(
        fixture.path(),
        &AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(ID).unwrap(),
            expected_revision_oid: initial.revision_oid.clone(),
            head: head_b.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    std::fs::File::create(&release).unwrap().write_all(b"go\n").unwrap();
    let first = first.join().unwrap();
    assert_eq!(
        second.unwrap(),
        AdvanceLocalPullRequestHeadOutcome::Refused(
            git_engine::LocalPullRequestAdvanceRefusal::Busy
        )
    );
    let AdvanceLocalPullRequestHeadOutcome::Advanced(winner) = first else {
        panic!("the lock owner must publish")
    };
    assert_eq!(winner.revision_oid, candidate_a.to_string());
    assert_eq!(winner.head_oid, head_a.to_string());
    assert_eq!(winner.revision, 1);
    assert_eq!(opened(fixture.path(), ID), winner);
    let metadata = fixture.repository.find_commit(candidate_a).unwrap();
    assert_eq!(metadata.parent_id(0).unwrap().to_string(), initial.revision_oid);
    assert_eq!(metadata.parent_id(1).unwrap(), fixture.base);
    assert_eq!(metadata.parent_id(2).unwrap(), head_a);
    let tree = metadata.tree().unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree.get_name(MANIFEST_NAME).unwrap().filemode(), FILE_MODE);
    assert_eq!(
        advance_local_pull_request_head(
            fixture.path(),
            &AdvanceLocalPullRequestHeadRequest {
                id: LocalPullRequestId::parse(ID).unwrap(),
                expected_revision_oid: initial.revision_oid.clone(),
                head: head_b.to_string(),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap(),
        AdvanceLocalPullRequestHeadOutcome::Refused(
            git_engine::LocalPullRequestAdvanceRefusal::Changed {
                expected_revision_oid: initial.revision_oid,
                observed_revision_oid: Some(candidate_a.to_string()),
            }
        )
    );
    assert!(fixture.repository.odb().unwrap().exists(candidate_b));
    fixture.repository.find_reference("refs/heads/a").unwrap().delete().unwrap();
    fixture.repository.find_reference("refs/heads/b").unwrap().delete().unwrap();
    expire_and_prune(&fixture.path);
    assert!(!fixture.repository.odb().unwrap().exists(candidate_b));
    assert!(!fixture.repository.odb().unwrap().exists(head_b));
    assert!(fixture.repository.odb().unwrap().exists(candidate_a));
    assert!(fixture.repository.odb().unwrap().exists(head_a));
}

fn delete_refs_except_local(repository: &Repository) {
    let names: Vec<String> = repository
        .references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_string())
        .filter(|name| !name.starts_with(LOCAL_PULL_REQUEST_REF_PREFIX))
        .collect();
    for name in names {
        repository.find_reference(&name).unwrap().delete().unwrap();
    }
}

fn isolated_git(path: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .output()
        .unwrap()
}

fn expire_and_prune(path: &Path) {
    let expire = isolated_git(
        path,
        &["reflog", "expire", "--expire=now", "--expire-unreachable=now", "--all"],
    );
    assert!(expire.status.success(), "{}", String::from_utf8_lossy(&expire.stderr));
    let prune = isolated_git(path, &["-c", "gc.cruftPacks=false", "prune", "--expire=now"]);
    assert!(prune.status.success(), "{}", String::from_utf8_lossy(&prune.stderr));
}

fn assert_remote_has_no_local_pr_objects(remote: &Repository, metadata: Oid) {
    let references: Vec<String> = remote
        .references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_string())
        .collect();
    assert!(!references.is_empty());
    let local: Vec<&String> =
        references.iter().filter(|name| name.starts_with(LOCAL_PULL_REQUEST_REF_PREFIX)).collect();
    assert!(local.is_empty(), "unexpected remote Local PR refs: {local:?}");
    assert!(!remote.odb().unwrap().exists(metadata));
}

#[test]
fn create_and_open_local_pull_request_round_trip_through_refs_namespace() {
    let left = Fixture::working(false);
    let right = Fixture::working(false);
    assert_eq!(left.base, right.base);
    assert_eq!(left.head, right.head);
    let first = left.create(ID);
    let second = right.create(ID);
    assert_eq!(first.revision_oid, second.revision_oid);
    assert_eq!(first, opened(left.path(), ID));
    let oid = Oid::from_str(&first.revision_oid).unwrap();
    assert_eq!(left.repository.refname_to_id(&local_ref(ID)).unwrap(), oid);
    let commit = left.repository.find_commit(oid).unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).unwrap(), left.base);
    assert_eq!(commit.parent_id(1).unwrap(), left.head);
    assert_eq!(commit.message_bytes(), METADATA_MESSAGE.as_bytes());
    assert_eq!(commit.author().name().unwrap(), METADATA_AUTHOR);
    assert_eq!(commit.author().when().seconds(), 0);
    let tree = commit.tree().unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree.get_name(MANIFEST_NAME).unwrap().filemode(), FILE_MODE);
    assert_eq!(
        metadata_tree_and_manifest(&left.repository, oid).2,
        manifest_bytes(ID, TITLE, "open", left.base, left.head, 0, 3),
    );
}

#[test]
fn historical_local_pull_request_revision_preserves_original_diff_commits() {
    let fixture = Fixture::working(false);
    let initial = fixture.create(ID);
    let next_head = commit(&fixture.repository, Some(HEAD_REF), &[fixture.head], "next\n", "next");
    let advanced = advance_local_pull_request_head(
        fixture.path(),
        &AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(ID).unwrap(),
            expected_revision_oid: initial.revision_oid.clone(),
            head: next_head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(matches!(advanced, AdvanceLocalPullRequestHeadOutcome::Advanced(_)));
    let historical = open_local_pull_request_revision(
        fixture.path(),
        &LocalPullRequestId::parse(ID).unwrap(),
        &initial.revision_oid,
    )
    .unwrap();
    let OpenLocalPullRequestOutcome::Found(historical) = historical else {
        panic!("historical revision missing")
    };
    assert_eq!(historical.base_oid, initial.base_oid);
    assert_eq!(historical.head_oid, initial.head_oid);
    let current = opened(fixture.path(), ID);
    assert_ne!(current.head_oid, historical.head_oid);
}

#[test]
fn create_collision_never_replaces_the_existing_local_pull_request() {
    let fixture = Fixture::working(false);
    let created = fixture.create(ID);
    let before = metadata_tree_and_manifest(
        &fixture.repository,
        Oid::from_str(&created.revision_oid).unwrap(),
    );
    let collision = create_local_pull_request(
        fixture.path(),
        &create_request(ID, fixture.base, fixture.head),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(matches!(
        collision,
        CreateLocalPullRequestOutcome::Refused(LocalPullRequestCreateRefusal::AlreadyExists { .. })
    ));
    assert_eq!(
        metadata_tree_and_manifest(
            &fixture.repository,
            fixture.repository.refname_to_id(&local_ref(ID)).unwrap()
        ),
        before
    );

    let locked_id = LocalPullRequestId::parse("locked").unwrap();
    let locked_ref = local_ref(locked_id.as_str());
    let mut transaction = fixture.repository.transaction().unwrap();
    transaction.lock_ref(&locked_ref).unwrap();
    let locked = create_local_pull_request(
        fixture.path(),
        &CreateLocalPullRequestRequest {
            id: locked_id,
            title: TITLE.to_string(),
            base: fixture.base.to_string(),
            head: fixture.head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(locked, CreateLocalPullRequestOutcome::Refused(LocalPullRequestCreateRefusal::Busy));
}

#[test]
fn head_advance_preserves_previous_metadata_as_first_parent_and_pins_current_comparison() {
    let fixture = Fixture::working(false);
    let initial = fixture.create(ID);
    let next_head =
        commit(&fixture.repository, Some("refs/heads/next"), &[fixture.head], "next\n", "next");
    let next = advanced(fixture.path(), ID, &initial.revision_oid, next_head);
    let metadata =
        fixture.repository.find_commit(Oid::from_str(&next.revision_oid).unwrap()).unwrap();
    assert_eq!(metadata.parent_id(0).unwrap().to_string(), initial.revision_oid);
    assert_eq!(metadata.parent_id(1).unwrap(), fixture.base);
    assert_eq!(metadata.parent_id(2).unwrap(), next_head);
    assert_eq!(next.base_oid, initial.base_oid);
    assert_eq!(next.title, initial.title);
    assert_eq!(next.revision, initial.revision + 1);
    assert!(fixture.repository.find_commit(fixture.head).is_ok());
}

#[test]
fn source_ref_deletion_and_hermetic_prune_preserve_local_pull_request_graph() {
    for divergent in [false, true] {
        let fixture = Fixture::working(divergent);
        let record = fixture.create(ID);
        let metadata = Oid::from_str(&record.revision_oid).unwrap();
        let (tree, blob, _) = metadata_tree_and_manifest(&fixture.repository, metadata);
        delete_refs_except_local(&fixture.repository);
        expire_and_prune(&fixture.path);
        let reopened = Repository::open(&fixture.path).unwrap();
        let database = reopened.odb().unwrap();
        for oid in [metadata, tree, blob, fixture.base, fixture.head] {
            assert!(database.exists(oid), "missing retained object {oid}");
        }
        assert_eq!(opened(fixture.path(), ID), record);
    }
}

#[test]
fn hostile_manifest_predecessor_and_comparison_fixtures_refuse_whole_list() {
    let malformed = Fixture::working(false);
    malformed.create("good");
    let malformed_oid = raw_metadata(
        &malformed.repository,
        b"{\"schema_version\":1",
        &[malformed.base, malformed.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&malformed.repository, "bad", malformed_oid);
    assert!(matches!(opened(malformed.path(), "good"), LocalPullRequest { .. }));
    assert!(matches!(
        list_local_pull_requests(malformed.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::InvalidManifest
        ))
    ));

    let broken = Fixture::working(false);
    broken.create("good");
    let broken_oid = raw_metadata(
        &broken.repository,
        &manifest_bytes("bad", TITLE, "open", broken.base, broken.head, 1, 1),
        &[broken.base],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&broken.repository, "bad", broken_oid);
    assert!(matches!(opened(broken.path(), "good"), LocalPullRequest { .. }));
    assert!(matches!(
        list_local_pull_requests(broken.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::BrokenParentLayout
        ))
    ));

    let missing = Fixture::working(false);
    missing.create("good");
    let missing_head = Oid::from_str("1111111111111111111111111111111111111111").unwrap();
    let missing_oid = raw_metadata(
        &missing.repository,
        &manifest_bytes("bad", TITLE, "open", missing.base, missing_head, 0, 1),
        &[missing.base, missing.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&missing.repository, "bad", missing_oid);
    assert!(matches!(opened(missing.path(), "good"), LocalPullRequest { .. }));
    assert!(matches!(
        list_local_pull_requests(missing.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::MissingComparisonCommit { object: "head commit" }
        ))
    ));
}

#[test]
fn gitvane_branch_push_apis_do_not_export_local_pull_request_refs_or_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let remote_path = directory.path().join("remote.git");
    let remote = Repository::init_bare(&remote_path).unwrap();
    let root = commit(&remote, Some(MAIN_REF), &[], "root\n", "root");
    remote.set_head(MAIN_REF).unwrap();
    let local_path = directory.path().join("local");
    let local = Repository::clone(remote_path.to_str().unwrap(), &local_path).unwrap();
    let hooks = local.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-push");
    #[cfg(unix)]
    script_fixture::write_executable(&hook, "#!/bin/sh\nexit 0\n");
    #[cfg(not(unix))]
    std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    local.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    let advanced_main = commit(&local, Some(MAIN_REF), &[root], "main\n", "main");
    local.set_head(MAIN_REF).unwrap();
    let local_pr = created(create_local_pull_request(
        local_path.to_str().unwrap(),
        &create_request(ID, root, advanced_main),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ));
    let metadata = Oid::from_str(&local_pr.revision_oid).unwrap();
    local.config().unwrap().set_str("remote.origin.push", "+refs/*:refs/*").unwrap();
    git_engine::push_branch(
        local_path.to_str().unwrap(),
        &PushRequest {
            remote_name: "origin".to_string(),
            branch_name: "main".to_string(),
            force: false,
        },
        &RefusingCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_remote_has_no_local_pr_objects(&remote, metadata);

    let lease_head = commit(&local, Some("refs/heads/lease"), &[advanced_main], "lease\n", "lease");
    let outcome = lease_push_submission_layer(
        local_path.to_str().unwrap(),
        "origin",
        &StackSubmissionLayer {
            branch_name: "lease".to_string(),
            tip_oid: lease_head.to_string(),
            provider_binding: None,
        },
        &StackSubmissionRemoteTip::Absent,
        &RefusingCredentials,
    )
    .unwrap();
    assert!(matches!(outcome, git_engine::SubmissionLeasePushOutcome::Pushed));
    assert_eq!(remote.refname_to_id("refs/heads/lease").unwrap(), lease_head);
    assert_remote_has_no_local_pr_objects(&remote, metadata);
}
