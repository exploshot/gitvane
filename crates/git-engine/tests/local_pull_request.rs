use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[cfg(unix)]
use std::fs;

use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, CredentialRequest,
    CredentialSource, GitCredential, LOCAL_PULL_REQUEST_REF_PREFIX, ListLocalPullRequestsOutcome,
    LocalPullRequest, LocalPullRequestAdvanceRefusal, LocalPullRequestCorruption,
    LocalPullRequestCreateRefusal, LocalPullRequestId, LocalPullRequestReadRefusal,
    MAX_LOCAL_PR_MANIFEST_BYTES, MAX_LOCAL_PR_METADATA_COMMIT_BYTES,
    MAX_LOCAL_PR_METADATA_TREE_BYTES, MAX_LOCAL_PULL_REQUEST_ID_BYTES,
    MAX_LOCAL_PULL_REQUEST_TITLE_BYTES, MAX_LOCAL_PULL_REQUESTS, OpenLocalPullRequestOutcome,
    PushRequest, advance_local_pull_request_head, create_local_pull_request, diff_tree_to_tree,
    lease_push_submission_layer, list_local_pull_requests, open_local_pull_request,
    open_local_pull_request_revision,
};
use git2::{ObjectType, Oid, Repository, Signature, Time};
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

    fn bare() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("repository.git");
        let repository = Repository::init_bare(&path).unwrap();
        let root = commit(&repository, Some("refs/heads/root"), &[], "root\n", "root");
        let base = commit(&repository, Some(BASE_REF), &[root], "base\n", "base");
        let head = commit(&repository, Some(HEAD_REF), &[base], "head\n", "head");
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
    if schema == 2 {
        format!(
            "{{\"schema_version\":{schema},\"id\":\"{id}\",\"title\":\"{title}\",\"state\":\"{state}\",\"base_oid\":\"{base}\",\"head_oid\":\"{head}\",\"revision\":{revision},\"threads\":[]}}"
        )
        .into_bytes()
    } else {
        format!(
            "{{\"schema_version\":{schema},\"id\":\"{id}\",\"title\":\"{title}\",\"state\":\"{state}\",\"base_oid\":\"{base}\",\"head_oid\":\"{head}\",\"revision\":{revision}}}"
        )
        .into_bytes()
    }
}

fn manifest_bytes_with_values(
    id: &str,
    title: &str,
    state: &str,
    base: &str,
    head: &str,
    revision: &str,
) -> Vec<u8> {
    format!(
        "{{\"schema_version\":1,\"id\":\"{id}\",\"title\":\"{title}\",\"state\":\"{state}\",\"base_oid\":\"{base}\",\"head_oid\":\"{head}\",\"revision\":{revision}}}"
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

fn raw_metadata_with_parent_oids(repository: &Repository, manifest: &[u8], parents: &[Oid]) -> Oid {
    let blob = repository.blob(manifest).unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert(MANIFEST_NAME, blob, FILE_MODE).unwrap();
    let tree = builder.write().unwrap();
    let parents = parents.iter().map(|parent| format!("parent {parent}\n")).collect::<String>();
    let bytes = format!(
        "tree {tree}\n{parents}author {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\ncommitter {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\n\n{METADATA_MESSAGE}"
    );
    repository.odb().unwrap().write(ObjectType::Commit, bytes.as_bytes()).unwrap()
}

fn metadata_commit_with_tree(repository: &Repository, tree_oid: Oid, parents: &[Oid]) -> Oid {
    let tree = repository.find_tree(tree_oid).unwrap();
    let parents =
        parents.iter().map(|oid| repository.find_commit(*oid).unwrap()).collect::<Vec<_>>();
    let parents = parents.iter().collect::<Vec<_>>();
    let signature = metadata_signature();
    repository.commit(None, &signature, &signature, METADATA_MESSAGE, &tree, &parents).unwrap()
}

fn fixture_with_valid_list_population() -> Fixture {
    let fixture = Fixture::working(false);
    let record = fixture.create("good");
    match list_local_pull_requests(fixture.path()).unwrap() {
        ListLocalPullRequestsOutcome::Listed(records) => assert_eq!(records, vec![record]),
        other => panic!("expected valid list population, got {other:?}"),
    }
    fixture
}

fn refused_whole_list(fixture: &Fixture) -> LocalPullRequestCorruption {
    match list_local_pull_requests(fixture.path()).unwrap() {
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(cause)) => cause,
        other => panic!("expected whole-list refusal, got {other:?}"),
    }
}

fn replace_local_ref(repository: &Repository, id: &str, oid: Oid) {
    repository.reference(&local_ref(id), oid, true, METADATA_REFLOG).unwrap();
}

fn replace_local_ref_with_missing_target(repository: &Repository, id: &str, oid: Oid) {
    let reference = repository.path().join(local_ref(id));
    std::fs::create_dir_all(reference.parent().unwrap()).unwrap();
    std::fs::write(reference, format!("{oid}\n")).unwrap();
}

fn metadata_tree_and_manifest(repository: &Repository, oid: Oid) -> (Oid, Oid, Vec<u8>) {
    let metadata = repository.find_commit(oid).unwrap();
    let tree = metadata.tree().unwrap();
    let entry = tree.get_name(MANIFEST_NAME).unwrap();
    let blob = repository.find_blob(entry.id()).unwrap();
    (tree.id(), blob.id(), blob.content().to_vec())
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

fn delete_all_refs(repository: &Repository) {
    let names: Vec<String> = repository
        .references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_string())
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
        manifest_bytes(ID, TITLE, "open", left.base, left.head, 0, 2),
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
fn local_pull_request_id_and_title_bounds_are_validated() {
    let first = format!("a{}", "x".repeat(MAX_LOCAL_PULL_REQUEST_ID_BYTES - 1));
    let last = format!("a{}", "x".repeat(MAX_LOCAL_PULL_REQUEST_ID_BYTES));
    assert!(LocalPullRequestId::parse(&first).is_ok());
    assert!(LocalPullRequestId::parse(&last).is_err());
    for invalid in ["", "Upper", "a/b", "a.b", "a..b", "a@{b", "a.lock", "a b", "a\u{0000}", "é"] {
        assert!(LocalPullRequestId::parse(invalid).is_err(), "accepted {invalid:?}");
    }
    let fixture = Fixture::working(false);
    let valid = CreateLocalPullRequestRequest {
        id: LocalPullRequestId::parse("title-max").unwrap(),
        title: "x".repeat(MAX_LOCAL_PULL_REQUEST_TITLE_BYTES),
        base: fixture.base.to_string(),
        head: fixture.head.to_string(),
    };
    assert!(matches!(
        create_local_pull_request(
            fixture.path(),
            &valid,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        CreateLocalPullRequestOutcome::Created(_)
    ));
    for (id, title) in [
        ("title-empty", String::new()),
        ("title-over", "x".repeat(MAX_LOCAL_PULL_REQUEST_TITLE_BYTES + 1)),
        ("title-nul", "a\0b".to_string()),
        ("title-control", "a\u{001f}b".to_string()),
    ] {
        let request = CreateLocalPullRequestRequest {
            id: LocalPullRequestId::parse(id).unwrap(),
            title,
            base: fixture.base.to_string(),
            head: fixture.head.to_string(),
        };
        assert!(matches!(
            create_local_pull_request(
                fixture.path(),
                &request,
                git_engine::GitEnvironmentPolicy::ScrubInherited
            ),
            Err(Error::Validation { .. })
        ));
    }
}

#[test]
fn divergent_base_and_head_are_accepted_and_drive_the_exact_tree_diff() {
    let fixture = Fixture::working(true);
    assert!(!fixture.repository.graph_descendant_of(fixture.head, fixture.base).unwrap());
    let record = fixture.create(ID);
    let files = diff_tree_to_tree(fixture.path(), &record.base_oid, &record.head_oid).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(record.base_oid, fixture.base.to_string());
    assert_eq!(record.head_oid, fixture.head.to_string());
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
fn equal_base_and_head_deduplicate_metadata_parents_and_survive_prune() {
    let fixture = Fixture::working(false);
    let record = created(create_local_pull_request(
        fixture.path(),
        &create_request(ID, fixture.base, fixture.base),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ));
    let metadata = Oid::from_str(&record.revision_oid).unwrap();
    assert_eq!(fixture.repository.find_commit(metadata).unwrap().parent_count(), 1);
    delete_refs_except_local(&fixture.repository);
    expire_and_prune(std::path::Path::new(fixture.path()));
    assert!(fixture.repository.odb().unwrap().exists(fixture.base));
    assert_eq!(opened(fixture.path(), ID), record);
}

#[test]
fn deleting_the_only_local_pr_ref_makes_its_private_graph_collectable() {
    let fixture = Fixture::working(true);
    let record = fixture.create(ID);
    let metadata = Oid::from_str(&record.revision_oid).unwrap();
    delete_all_refs(&fixture.repository);
    expire_and_prune(&fixture.path);
    let database = fixture.repository.odb().unwrap();
    assert!(!database.exists(metadata));
    assert!(!database.exists(fixture.base));
    assert!(!database.exists(fixture.head));
}

#[test]
fn list_counts_before_decode_sorts_by_id_and_fails_on_any_namespace_damage() {
    let empty = Fixture::working(false);
    assert!(matches!(
        list_local_pull_requests(empty.path()).unwrap(),
        ListLocalPullRequestsOutcome::Listed(records) if records.is_empty()
    ));

    let sorted = Fixture::working(false);
    for id in ["zeta", "alpha", "middle"] {
        sorted.create(id);
    }
    let listed = match list_local_pull_requests(sorted.path()).unwrap() {
        ListLocalPullRequestsOutcome::Listed(records) => records,
        other => panic!("expected list, got {other:?}"),
    };
    assert_eq!(listed.len(), 3);
    assert_eq!(
        listed.iter().map(|record| record.id.as_str()).collect::<Vec<_>>(),
        vec!["alpha", "middle", "zeta"]
    );

    let overflow = Fixture::working(false);
    for index in 0..=MAX_LOCAL_PULL_REQUESTS {
        overflow
            .repository
            .reference(
                &format!("{LOCAL_PULL_REQUEST_REF_PREFIX}item-{index:04}"),
                overflow.base,
                false,
                METADATA_REFLOG,
            )
            .unwrap();
    }
    assert!(matches!(
        list_local_pull_requests(overflow.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(
            LocalPullRequestReadRefusal::NamespaceLimit {
                observed_at_least,
                max: MAX_LOCAL_PULL_REQUESTS
            }
        ) if observed_at_least == MAX_LOCAL_PULL_REQUESTS + 1
    ));

    let exact = Fixture::working(false);
    for index in 0..MAX_LOCAL_PULL_REQUESTS {
        exact.create(&format!("item-{index:04}"));
    }
    match list_local_pull_requests(exact.path()).unwrap() {
        ListLocalPullRequestsOutcome::Listed(records) => {
            assert_eq!(records.len(), MAX_LOCAL_PULL_REQUESTS)
        }
        other => panic!("expected exact-bound list, got {other:?}"),
    }

    let nested = Fixture::working(false);
    nested.create("good");
    nested
        .repository
        .reference("refs/local-prs/bad/nested", nested.base, false, METADATA_REFLOG)
        .unwrap();
    assert!(matches!(
        list_local_pull_requests(nested.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::MalformedReference { .. }
        ))
    ));

    let extra = Fixture::working(false);
    let manifest = manifest_bytes(ID, TITLE, "open", extra.base, extra.head, 0, 1);
    let oid = raw_metadata(
        &extra.repository,
        &manifest,
        &[extra.base, extra.head],
        true,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&extra.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(extra.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::InvalidTreeShape
        ))
    ));

    let oversized = Fixture::working(false);
    let bytes = vec![b'x'; MAX_LOCAL_PR_MANIFEST_BYTES + 1];
    let oid = raw_metadata(
        &oversized.repository,
        &bytes,
        &[oversized.base, oversized.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&oversized.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(oversized.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::ObjectTooLarge { object: "manifest blob", .. }
        ))
    ));

    let oversized_commit = Fixture::working(false);
    let oid = oversized_commit
        .repository
        .odb()
        .unwrap()
        .write(ObjectType::Commit, &vec![b'x'; MAX_LOCAL_PR_METADATA_COMMIT_BYTES + 1])
        .unwrap();
    replace_local_ref(&oversized_commit.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(oversized_commit.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::ObjectTooLarge { object: "metadata commit", .. }
        ))
    ));

    let oversized_tree = Fixture::working(false);
    let manifest =
        manifest_bytes(ID, TITLE, "open", oversized_tree.base, oversized_tree.head, 0, 1);
    let blob = oversized_tree.repository.blob(&manifest).unwrap();
    let mut builder = oversized_tree.repository.treebuilder(None).unwrap();
    builder.insert(MANIFEST_NAME, blob, FILE_MODE).unwrap();
    for index in 0..256 {
        builder.insert(format!("padding-{index:04}"), blob, FILE_MODE).unwrap();
    }
    let tree_oid = builder.write().unwrap();
    assert!(
        oversized_tree.repository.odb().unwrap().read_header(tree_oid).unwrap().0
            > MAX_LOCAL_PR_METADATA_TREE_BYTES
    );
    let tree = oversized_tree.repository.find_tree(tree_oid).unwrap();
    let base = oversized_tree.repository.find_commit(oversized_tree.base).unwrap();
    let head = oversized_tree.repository.find_commit(oversized_tree.head).unwrap();
    let signature = metadata_signature();
    let oid = oversized_tree
        .repository
        .commit(None, &signature, &signature, METADATA_MESSAGE, &tree, &[&base, &head])
        .unwrap();
    replace_local_ref(&oversized_tree.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(oversized_tree.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::ObjectTooLarge { object: "metadata tree", .. }
        ))
    ));

    let extra_header = Fixture::working(false);
    let manifest = manifest_bytes(ID, TITLE, "open", extra_header.base, extra_header.head, 0, 1);
    let oid = raw_metadata(
        &extra_header.repository,
        &manifest,
        &[extra_header.base, extra_header.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    let database = extra_header.repository.odb().unwrap();
    let mut bytes = database.read(oid).unwrap().data().to_vec();
    let separator = bytes.windows(2).position(|window| window == b"\n\n").unwrap();
    bytes.splice(separator + 1..separator + 1, b"encoding UTF-8\n".iter().copied());
    let oid = database.write(ObjectType::Commit, &bytes).unwrap();
    replace_local_ref(&extra_header.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(extra_header.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::InvalidManifest
        ))
    ));

    let unknown = Fixture::working(false);
    let manifest = manifest_bytes(ID, TITLE, "open", unknown.base, unknown.head, 0, 3);
    let oid = raw_metadata(
        &unknown.repository,
        &manifest,
        &[unknown.base, unknown.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&unknown.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(unknown.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::UnsupportedSchema { version: 3 }
        ))
    ));

    let symbolic = Fixture::working(false);
    symbolic
        .repository
        .reference_symbolic(&local_ref(ID), HEAD_REF, false, METADATA_REFLOG)
        .unwrap();
    assert!(matches!(
        list_local_pull_requests(symbolic.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::SymbolicReference { .. }
        ))
    ));

    let wrong_kind = Fixture::working(false);
    let blob = wrong_kind.repository.blob(b"not a commit").unwrap();
    replace_local_ref(&wrong_kind.repository, ID, blob);
    assert!(matches!(
        list_local_pull_requests(wrong_kind.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::WrongObjectKind { object: "metadata commit" }
        ))
    ));

    let wrong_mode = Fixture::working(false);
    let manifest = manifest_bytes(ID, TITLE, "open", wrong_mode.base, wrong_mode.head, 0, 1);
    let oid = raw_metadata(
        &wrong_mode.repository,
        &manifest,
        &[wrong_mode.base, wrong_mode.head],
        false,
        0o100755,
        METADATA_MESSAGE,
    );
    replace_local_ref(&wrong_mode.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(wrong_mode.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::InvalidTreeShape
        ))
    ));

    let unknown_state = Fixture::working(false);
    let manifest =
        manifest_bytes(ID, TITLE, "future", unknown_state.base, unknown_state.head, 0, 1);
    let oid = raw_metadata(
        &unknown_state.repository,
        &manifest,
        &[unknown_state.base, unknown_state.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&unknown_state.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(unknown_state.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::UnsupportedState
        ))
    ));

    let trailing = Fixture::working(false);
    let mut manifest = manifest_bytes(ID, TITLE, "open", trailing.base, trailing.head, 0, 1);
    manifest.push(b'\n');
    let oid = raw_metadata(
        &trailing.repository,
        &manifest,
        &[trailing.base, trailing.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&trailing.repository, ID, oid);
    assert!(matches!(
        list_local_pull_requests(trailing.path()).unwrap(),
        ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::InvalidManifest
        ))
    ));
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
fn comparison_commit_object_read_failure_is_a_git_error() {
    let fixture = Fixture::working(false);
    fixture.create(ID);
    let oid = fixture.head.to_string();
    let object_path = fixture.repository.path().join("objects").join(&oid[..2]).join(&oid[2..]);
    std::fs::remove_file(&object_path).unwrap();
    std::fs::write(&object_path, b"broken compressed object").unwrap();
    let id = LocalPullRequestId::parse(ID).unwrap();

    let error = open_local_pull_request(fixture.path(), &id).unwrap_err();
    assert!(
        matches!(error, Error::Git { operation: "read_local_pull_request_comparison_header", .. }),
        "{error:?}"
    );
}

#[test]
fn hostile_stored_local_pull_request_matrix_refuses_whole_list() {
    let noncanonical_ref = fixture_with_valid_list_population();
    noncanonical_ref
        .repository
        .reference("refs/local-prs/Upper", noncanonical_ref.base, false, METADATA_REFLOG)
        .unwrap();
    assert!(matches!(
        refused_whole_list(&noncanonical_ref),
        LocalPullRequestCorruption::MalformedReference { .. }
    ));

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let non_utf8_ref = fixture_with_valid_list_population();
        let directory = non_utf8_ref.repository.path().join("refs/local-prs");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(std::ffi::OsStr::from_bytes(b"\xffbad")),
            format!("{}\n", non_utf8_ref.base),
        )
        .unwrap();
        assert!(matches!(
            refused_whole_list(&non_utf8_ref),
            LocalPullRequestCorruption::MalformedReference { .. }
        ));
    }

    let duplicate = fixture_with_valid_list_population();
    let duplicate_manifest = format!(
        "{{\"schema_version\":1,\"id\":\"bad\",\"id\":\"bad\",\"title\":\"{TITLE}\",\"state\":\"open\",\"base_oid\":\"{}\",\"head_oid\":\"{}\",\"revision\":0}}",
        duplicate.base, duplicate.head
    );
    let duplicate_oid = raw_metadata(
        &duplicate.repository,
        duplicate_manifest.as_bytes(),
        &[duplicate.base, duplicate.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&duplicate.repository, "bad", duplicate_oid);
    assert!(matches!(refused_whole_list(&duplicate), LocalPullRequestCorruption::InvalidManifest));

    let unknown = fixture_with_valid_list_population();
    let unknown_manifest = format!(
        "{{\"schema_version\":1,\"id\":\"bad\",\"title\":\"{TITLE}\",\"state\":\"open\",\"base_oid\":\"{}\",\"head_oid\":\"{}\",\"revision\":0,\"future\":true}}",
        unknown.base, unknown.head
    );
    let unknown_oid = raw_metadata(
        &unknown.repository,
        unknown_manifest.as_bytes(),
        &[unknown.base, unknown.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&unknown.repository, "bad", unknown_oid);
    assert!(matches!(refused_whole_list(&unknown), LocalPullRequestCorruption::InvalidManifest));

    let revision = fixture_with_valid_list_population();
    let revision_oid = raw_metadata(
        &revision.repository,
        &manifest_bytes_with_values(
            "bad",
            TITLE,
            "open",
            &revision.base.to_string(),
            &revision.head.to_string(),
            "1.5",
        ),
        &[revision.base, revision.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&revision.repository, "bad", revision_oid);
    assert!(matches!(refused_whole_list(&revision), LocalPullRequestCorruption::InvalidManifest));

    for title_text in [
        String::new(),
        "bad\\u001f".to_string(),
        "x".repeat(MAX_LOCAL_PULL_REQUEST_TITLE_BYTES + 1),
    ] {
        let fixture = fixture_with_valid_list_population();
        let manifest = manifest_bytes_with_values(
            "bad",
            &title_text,
            "open",
            &fixture.base.to_string(),
            &fixture.head.to_string(),
            "0",
        );
        let oid = raw_metadata(
            &fixture.repository,
            &manifest,
            &[fixture.base, fixture.head],
            false,
            FILE_MODE,
            METADATA_MESSAGE,
        );
        replace_local_ref(&fixture.repository, "bad", oid);
        assert!(matches!(
            refused_whole_list(&fixture),
            LocalPullRequestCorruption::InvalidManifest
        ));
    }

    for base in [
        "0000000000000000000000000000000000000000".to_string(),
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
    ] {
        let fixture = fixture_with_valid_list_population();
        let oid = raw_metadata(
            &fixture.repository,
            &manifest_bytes_with_values(
                "bad",
                TITLE,
                "open",
                &base,
                &fixture.head.to_string(),
                "0",
            ),
            &[fixture.base, fixture.head],
            false,
            FILE_MODE,
            METADATA_MESSAGE,
        );
        replace_local_ref(&fixture.repository, "bad", oid);
        assert!(matches!(
            refused_whole_list(&fixture),
            LocalPullRequestCorruption::InvalidManifest
        ));
    }

    let wrong_comparison = fixture_with_valid_list_population();
    let blob = wrong_comparison.repository.blob(b"not a comparison commit").unwrap();
    let wrong_comparison_oid = raw_metadata(
        &wrong_comparison.repository,
        &manifest_bytes_with_values(
            "bad",
            TITLE,
            "open",
            &blob.to_string(),
            &wrong_comparison.head.to_string(),
            "0",
        ),
        &[wrong_comparison.base, wrong_comparison.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&wrong_comparison.repository, "bad", wrong_comparison_oid);
    assert!(matches!(
        refused_whole_list(&wrong_comparison),
        LocalPullRequestCorruption::WrongObjectKind { object: "base commit" }
    ));

    let inconsistent_id = fixture_with_valid_list_population();
    let inconsistent_id_oid = raw_metadata(
        &inconsistent_id.repository,
        &manifest_bytes("other", TITLE, "open", inconsistent_id.base, inconsistent_id.head, 0, 1),
        &[inconsistent_id.base, inconsistent_id.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&inconsistent_id.repository, "bad", inconsistent_id_oid);
    assert!(matches!(
        refused_whole_list(&inconsistent_id),
        LocalPullRequestCorruption::InconsistentId
    ));

    let predecessor = fixture_with_valid_list_population();
    let previous = raw_metadata(
        &predecessor.repository,
        &manifest_bytes("bad", TITLE, "open", predecessor.base, predecessor.head, 0, 1),
        &[predecessor.base, predecessor.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    let current = raw_metadata(
        &predecessor.repository,
        &manifest_bytes("bad", "changed", "open", predecessor.base, predecessor.head, 1, 1),
        &[previous, predecessor.base, predecessor.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&predecessor.repository, "bad", current);
    assert!(matches!(
        refused_whole_list(&predecessor),
        LocalPullRequestCorruption::InconsistentPredecessor
    ));

    let missing_manifest = fixture_with_valid_list_population();
    let empty_tree = missing_manifest.repository.treebuilder(None).unwrap().write().unwrap();
    let missing_manifest_oid = metadata_commit_with_tree(
        &missing_manifest.repository,
        empty_tree,
        &[missing_manifest.base, missing_manifest.head],
    );
    replace_local_ref(&missing_manifest.repository, "bad", missing_manifest_oid);
    assert!(matches!(
        refused_whole_list(&missing_manifest),
        LocalPullRequestCorruption::InvalidTreeShape
    ));

    let wrong_entry = fixture_with_valid_list_population();
    let wrong_tree = wrong_entry.repository.treebuilder(None).unwrap().write().unwrap();
    let mut builder = wrong_entry.repository.treebuilder(None).unwrap();
    builder.insert(MANIFEST_NAME, wrong_tree, 0o040000).unwrap();
    let wrong_entry_oid = metadata_commit_with_tree(
        &wrong_entry.repository,
        builder.write().unwrap(),
        &[wrong_entry.base, wrong_entry.head],
    );
    replace_local_ref(&wrong_entry.repository, "bad", wrong_entry_oid);
    assert!(matches!(
        refused_whole_list(&wrong_entry),
        LocalPullRequestCorruption::InvalidTreeShape
    ));

    let missing_target = fixture_with_valid_list_population();
    let absent = Oid::from_str("1111111111111111111111111111111111111111").unwrap();
    replace_local_ref_with_missing_target(&missing_target.repository, "bad", absent);
    assert!(matches!(
        refused_whole_list(&missing_target),
        LocalPullRequestCorruption::MissingObject { object: "metadata commit" }
    ));
}

#[test]
fn oversized_predecessor_is_refused_from_its_odb_header() {
    let fixture = Fixture::working(false);
    let predecessor = fixture
        .repository
        .odb()
        .unwrap()
        .write(ObjectType::Commit, &vec![b'x'; MAX_LOCAL_PR_METADATA_COMMIT_BYTES + 1])
        .unwrap();
    let current = raw_metadata_with_parent_oids(
        &fixture.repository,
        &manifest_bytes(ID, TITLE, "open", fixture.base, fixture.head, 1, 1),
        &[predecessor, fixture.base, fixture.head],
    );
    replace_local_ref(&fixture.repository, ID, current);
    assert!(matches!(
        open_local_pull_request(fixture.path(), &LocalPullRequestId::parse(ID).unwrap()).unwrap(),
        OpenLocalPullRequestOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(
            LocalPullRequestCorruption::ObjectTooLarge { object: "metadata commit", .. }
        ))
    ));
}

#[test]
fn maximum_revision_refuses_head_advance_without_publishing_objects() {
    let fixture = Fixture::working(false);
    let predecessor_manifest =
        manifest_bytes(ID, TITLE, "open", fixture.base, fixture.head, u64::MAX - 1, 1);
    let predecessor = raw_metadata(
        &fixture.repository,
        &predecessor_manifest,
        &[fixture.base, fixture.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    let current_manifest =
        manifest_bytes(ID, TITLE, "open", fixture.base, fixture.head, u64::MAX, 1);
    let current = raw_metadata(
        &fixture.repository,
        &current_manifest,
        &[predecessor, fixture.base, fixture.head],
        false,
        FILE_MODE,
        METADATA_MESSAGE,
    );
    replace_local_ref(&fixture.repository, ID, current);
    let request = AdvanceLocalPullRequestHeadRequest {
        id: LocalPullRequestId::parse(ID).unwrap(),
        expected_revision_oid: current.to_string(),
        head: fixture.head.to_string(),
    };
    assert_eq!(
        advance_local_pull_request_head(
            fixture.path(),
            &request,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        AdvanceLocalPullRequestHeadOutcome::Refused(
            LocalPullRequestAdvanceRefusal::RevisionExhausted
        )
    );
    assert_eq!(fixture.repository.refname_to_id(&local_ref(ID)).unwrap(), current);
    let (tree, _, _) = metadata_tree_and_manifest(&fixture.repository, current);
    expire_and_prune(std::path::Path::new(fixture.path()));
    assert_eq!(fixture.repository.refname_to_id(&local_ref(ID)).unwrap(), current);
    assert!(fixture.repository.odb().unwrap().exists(tree));
}

#[test]
fn working_and_bare_repositories_have_the_same_local_pull_request_contract() {
    for fixture in [Fixture::working(false), Fixture::bare()] {
        let initial = fixture.create(ID);
        let next_head =
            commit(&fixture.repository, Some("refs/heads/next"), &[fixture.head], "next\n", "next");
        let next = advanced(fixture.path(), ID, &initial.revision_oid, next_head);
        assert_eq!(opened(fixture.path(), ID), next);
        assert!(matches!(
            list_local_pull_requests(fixture.path()).unwrap(),
            ListLocalPullRequestsOutcome::Listed(records) if records == vec![next]
        ));
    }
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

#[test]
fn corruption_display_text_carries_no_debug_artefacts() {
    let corruptions = [
        LocalPullRequestCorruption::MalformedReference { reference: "refs/pr/one".to_owned() },
        LocalPullRequestCorruption::SymbolicReference { reference: "refs/pr/one".to_owned() },
        LocalPullRequestCorruption::MissingTarget { reference: "refs/pr/one".to_owned() },
        LocalPullRequestCorruption::MissingObject { object: "manifest blob" },
        LocalPullRequestCorruption::WrongObjectKind { object: "manifest blob" },
        LocalPullRequestCorruption::ObjectTooLarge { object: "manifest blob", size: 9, max: 4 },
        LocalPullRequestCorruption::InvalidTreeShape,
        LocalPullRequestCorruption::InvalidManifest,
        LocalPullRequestCorruption::UnsupportedSchema { version: 7 },
        LocalPullRequestCorruption::UnsupportedState,
        LocalPullRequestCorruption::BrokenParentLayout,
        LocalPullRequestCorruption::MissingComparisonCommit { object: "base commit" },
        LocalPullRequestCorruption::InconsistentId,
        LocalPullRequestCorruption::InconsistentPredecessor,
    ];
    let mut covered: Vec<usize> = corruptions.iter().map(corruption_variant).collect();
    covered.sort_unstable();
    covered.dedup();
    assert_eq!(covered, (0..CORRUPTION_VARIANTS).collect::<Vec<_>>());
    for corruption in &corruptions {
        let text = corruption.to_string();
        assert!(!text.is_empty());
        assert!(!text.contains(['{', '}']), "{text}");
        assert!(!text.contains("::"), "{text}");
        assert!(!text.chars().any(|character| character.is_ascii_uppercase()), "{text}");
    }
}

const CORRUPTION_VARIANTS: usize = 14;

fn corruption_variant(corruption: &LocalPullRequestCorruption) -> usize {
    match corruption {
        LocalPullRequestCorruption::MalformedReference { .. } => 0,
        LocalPullRequestCorruption::SymbolicReference { .. } => 1,
        LocalPullRequestCorruption::MissingTarget { .. } => 2,
        LocalPullRequestCorruption::MissingObject { .. } => 3,
        LocalPullRequestCorruption::WrongObjectKind { .. } => 4,
        LocalPullRequestCorruption::ObjectTooLarge { .. } => 5,
        LocalPullRequestCorruption::InvalidTreeShape => 6,
        LocalPullRequestCorruption::InvalidManifest => 7,
        LocalPullRequestCorruption::UnsupportedSchema { .. } => 8,
        LocalPullRequestCorruption::UnsupportedState => 9,
        LocalPullRequestCorruption::BrokenParentLayout => 10,
        LocalPullRequestCorruption::MissingComparisonCommit { .. } => 11,
        LocalPullRequestCorruption::InconsistentId => 12,
        LocalPullRequestCorruption::InconsistentPredecessor => 13,
    }
}
