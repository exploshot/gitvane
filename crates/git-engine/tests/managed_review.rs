#![cfg(all(unix, debug_assertions))]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use git_engine::{
    ManagedReviewControl, ManagedReviewKey, ManagedReviewRemote, ManagedReviewRequest,
    ManagedReviewRoot, checked_review_file_diff,
    managed_review::{
        FETCH_DEPTH, MAX_SANDBOX_BYTES, ensure_managed_review_repository_with_driver as ensure,
        managed_review_copy_commit_with_budget, managed_review_matching_fallback_refs,
    },
    open_managed_review_repository,
};
use git2::{Oid, Repository, Signature};
use shared_errors::{
    Error, Result, ReviewRepositoryBudget as Budget, ReviewRepositoryRejection as Rejection,
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    app: PathBuf,
    source: PathBuf,
    root: ManagedReviewRoot,
    request: ManagedReviewRequest,
    next: Oid,
    calls: AtomicUsize,
    wants: Mutex<Vec<Vec<Oid>>>,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        fs::create_dir(&app).unwrap();
        let source = temp.path().join("fixture.git");
        let repo = Repository::init_bare(&source).unwrap();
        let base = commit(&repo, "base\n", None);
        let head = commit(&repo, "head\n", Some(base));
        let next = commit(&repo, "next\n", Some(head));
        let mut population = 0;
        repo.odb()
            .unwrap()
            .foreach(|_| {
                population += 1;
                true
            })
            .unwrap();
        assert!(population >= 9);
        let root = ManagedReviewRoot::open(&app).unwrap();
        let request = ManagedReviewRequest {
            key: ManagedReviewKey::parse("github.com", "123").unwrap(),
            remote: ManagedReviewRemote::parse("https://github.com/owner/repo.git", "github.com")
                .unwrap(),
            base,
            head,
            head_ref: "refs/pull/7/head".to_owned(),
            range_commits: 0,
        };
        Self {
            _temp: temp,
            app,
            source,
            root,
            request,
            next,
            calls: AtomicUsize::new(0),
            wants: Mutex::new(Vec::new()),
        }
    }
    fn fetch(&self, to: &Repository, wanted: &[Oid], control: &ManagedReviewControl) -> Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.wants.lock().unwrap().push(wanted.to_vec());
        assert!(!wanted.is_empty());
        assert!(wanted.len() <= 2);
        let from = Repository::open_bare(&self.source).unwrap();
        for oid in wanted {
            copy_object(&from, to, *oid);
            let commit = from.find_commit(*oid).unwrap();
            let tree = commit.tree().unwrap();
            copy_object(&from, to, tree.id());
            assert!(!tree.is_empty());
            for entry in tree.iter() {
                copy_object(&from, to, entry.id());
            }
        }
        control.check_progress(128, wanted.len())
    }
    fn path(&self) -> PathBuf {
        self.app.join("review-sandboxes-v1/github.com/123")
    }
}
fn commit(repo: &Repository, text: &str, parent: Option<Oid>) -> Oid {
    let blob = repo.blob(text.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("file.txt", blob, 0o100644).unwrap();
    let tree_id = builder.write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    let parents: Vec<_> = parent.into_iter().map(|oid| repo.find_commit(oid).unwrap()).collect();
    let refs: Vec<_> = parents.iter().collect();
    repo.commit(None, &signature, &signature, text, &tree, &refs).unwrap()
}
fn copy_object(from: &Repository, to: &Repository, oid: Oid) {
    let odb = from.odb().unwrap();
    let object = odb.read(oid).unwrap();
    assert_eq!(to.odb().unwrap().write(object.kind(), object.data()).unwrap(), oid);
}
fn reason<T>(result: Result<T>) -> Rejection {
    match result {
        Err(Error::ReviewRepository { reason }) => reason,
        Err(error) => panic!("wrong refusal: {error}"),
        Ok(_) => panic!("unexpected success"),
    }
}

#[test]
fn no_link_fixture_analysis_succeeds_via_bare_sandbox() {
    let fixture = Fixture::new();
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let repo = Repository::open_bare(lease.path()).unwrap();
    assert!(repo.is_bare());
    assert!(repo.workdir().is_none());
    let refs: Vec<_> =
        repo.references().unwrap().map(|value| value.unwrap().name().unwrap().to_owned()).collect();
    assert!(refs.len() >= 2);
    assert!(refs.iter().all(|name| name.starts_with("refs/gitvane/review/")));
    let diff = checked_review_file_diff(
        lease.path().to_str().unwrap(),
        &fixture.request.base.to_string(),
        &fixture.request.head.to_string(),
        "file.txt",
        None,
        &|| Ok(()),
    )
    .unwrap();
    assert!(diff.is_some());
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    assert!(!lease.path().join("FETCH_HEAD").exists());
}

#[test]
fn second_request_reuses_clone_and_fetches_only_missing_commits() {
    let fixture = Fixture::new();
    let first = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let second = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert_eq!(first.path(), second.path());
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    let mut next = fixture.request.clone();
    next.head = fixture.next;
    ensure(&fixture.root, &next, &ManagedReviewControl::new(), &|repo, wanted, control| {
        fixture.fetch(repo, wanted, control)
    })
    .unwrap();
    let wants = fixture.wants.lock().unwrap();
    assert!(wants.len() >= 2);
    assert_eq!(wants[1], [fixture.next]);
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    assert!(open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES).is_ok());
}

#[test]
fn copy_path_refuses_object_over_quota() {
    let fixture = Fixture::new();
    let source = Repository::open_bare(&fixture.source).unwrap();
    let destination = Repository::init_bare(fixture._temp.path().join("copy.git")).unwrap();
    let result = managed_review_copy_commit_with_budget(
        &source,
        &destination,
        fixture.request.base,
        TEST_BUDGET_BYTES,
        TEST_BUDGET_BYTES,
    );
    assert_eq!(reason(result), Rejection::OverBudget { resource: Budget::DiskBytes });
    let mut copied = 0;
    destination
        .odb()
        .unwrap()
        .foreach(|_| {
            copied += 1;
            true
        })
        .unwrap();
    assert!(copied > 0);
}

#[test]
fn crash_restart_does_not_accept_unpublished_objects() {
    let fixture = Fixture::new();
    let refusal = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| {
            fixture.fetch(repo, wanted, control)?;
            Err(Error::ReviewRepository { reason: Rejection::Interrupted })
        },
    );
    assert_eq!(reason(refusal), Rejection::Interrupted);
    let repo = Repository::open_bare(fixture.path()).unwrap();
    fixture
        .fetch(&repo, &[fixture.request.base, fixture.request.head], &ManagedReviewControl::new())
        .unwrap();
    assert!(repo.find_commit(fixture.request.head).is_ok());
    drop(repo);
    let restarted = ManagedReviewRoot::open(&fixture.app).unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&restarted, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    ensure(&restarted, &fixture.request, &ManagedReviewControl::new(), &|repo, wanted, control| {
        fixture.fetch(repo, wanted, control)
    })
    .unwrap();
    let wants = fixture.wants.lock().unwrap();
    assert!(wants.len() >= 3);
    assert_eq!(wants[2].len(), 2);
}

#[test]
fn sandbox_symlink_escape_is_rejected() {
    let fixture = Fixture::new();
    let host = fixture.app.join("review-sandboxes-v1/github.com");
    symlink(&fixture.source, &host).unwrap();
    assert_eq!(
        reason(ensure(
            &fixture.root,
            &fixture.request,
            &ManagedReviewControl::new(),
            &|_, _, _| panic!("network")
        )),
        Rejection::UnsafeDirectory
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    assert!(Repository::open_bare(&fixture.source).unwrap().find_commit(fixture.next).is_ok());
    fs::remove_file(&host).unwrap();
    fs::create_dir(&host).unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&fixture.source, host.join("123")).unwrap();
    assert_eq!(
        reason(ensure(
            &fixture.root,
            &fixture.request,
            &ManagedReviewControl::new(),
            &|_, _, _| panic!("network")
        )),
        Rejection::UnsafeDirectory
    );
}

#[test]
fn fetch_disables_hooks_submodules_redirects_and_unsafe_transports() {
    let fixture = Fixture::new();
    let mut refusals = Vec::new();
    for url in [
        "file:///tmp/repo.git",
        "ssh://github.com/owner/repo.git",
        "ext::sh malicious",
        "https://secret@github.com/owner/repo.git",
        "https://github.com:port/owner/repo.git",
        "https://github.com/owner/repo.git?redirect=evil",
        "https://github.com/owner/../repo.git",
    ] {
        refusals.push(reason(ManagedReviewRemote::parse(url, "github.com")));
    }
    assert!(refusals.len() >= 7);
    assert!(refusals.iter().all(|refusal| matches!(
        refusal,
        Rejection::UnsafeTransport | Rejection::OriginMismatch | Rejection::InvalidLocator
    )));
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| {
            assert!(repo.is_bare());
            assert!(repo.config().unwrap().entries(None).unwrap().next().is_none());
            fixture.fetch(repo, wanted, control)
        },
    )
    .unwrap();
    assert_eq!(FETCH_DEPTH, 1);
    assert!(!lease.path().join("FETCH_HEAD").exists());
    let config = lease.path().join("config");
    let original = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{original}[include]\npath=/tmp/hostile\n")).unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::IdentityMismatch
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn explicit_oid_refusal_uses_only_matching_bounded_pr_ref() {
    let fixture = Fixture::new();
    let advertised = vec![
        ("refs/heads/main".to_owned(), fixture.request.base),
        (fixture.request.head_ref.clone(), fixture.request.head),
        ("refs/heads/other".to_owned(), fixture.next),
    ];
    let wanted = [fixture.request.base, fixture.request.head];
    let refs =
        managed_review_matching_fallback_refs(&fixture.request, &wanted, &advertised).unwrap();
    assert!(refs.len() >= 2);
    assert_eq!(refs, ["refs/heads/main", "refs/pull/7/head"]);
    let moved = vec![
        ("refs/heads/main".to_owned(), fixture.request.base),
        (fixture.request.head_ref.clone(), fixture.next),
    ];
    assert_eq!(
        reason(managed_review_matching_fallback_refs(&fixture.request, &wanted, &moved)),
        Rejection::MissingCommit
    );
    assert_eq!(
        reason(managed_review_matching_fallback_refs(&fixture.request, &wanted, &advertised[1..])),
        Rejection::MissingCommit
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn failed_new_pair_preserves_published_pair() {
    let fixture = Fixture::new();
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let mut next = fixture.request.clone();
    next.head = fixture.next;
    let refusal =
        ensure(&fixture.root, &next, &ManagedReviewControl::new(), &|repo, wanted, control| {
            fixture.fetch(repo, wanted, control)?;
            Err(Error::ReviewRepository { reason: Rejection::FetchRefused })
        });
    assert_eq!(reason(refusal), Rejection::FetchRefused);
    assert!(
        open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).is_ok()
    );
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
}

const TEST_BUDGET_BYTES: u64 = 512 * 1024 * 1024;
const STORAGE_FIXTURE_REMOTE_ID: usize = 1000;
const STORAGE_POPULATION_FLOOR: usize = 3;

fn storage_request(fixture: &Fixture, index: usize) -> ManagedReviewRequest {
    let mut request = fixture.request.clone();
    request.key =
        ManagedReviewKey::parse("github.com", &(STORAGE_FIXTURE_REMOTE_ID + index).to_string())
            .unwrap();
    request
}

fn populate_storage(fixture: &Fixture) -> Vec<ManagedReviewRequest> {
    use git_engine::managed_review::MAX_SANDBOX_REPOSITORIES;
    let requests: Vec<_> =
        (0..MAX_SANDBOX_REPOSITORIES).map(|index| storage_request(fixture, index)).collect();
    for request in &requests {
        ensure(&fixture.root, request, &ManagedReviewControl::new(), &|repo, wanted, control| {
            fixture.fetch(repo, wanted, control)
        })
        .unwrap();
    }
    let population = fs::read_dir(fixture.path().parent().unwrap()).unwrap().count();
    assert!(population >= STORAGE_POPULATION_FLOOR);
    assert_eq!(population, requests.len());
    requests
}

#[test]
fn pinned_sync_over_budget_evicts_the_oldest_unpinned_repository() {
    use git_engine::managed_review::MAX_SANDBOX_REPOSITORIES;
    let fixture = Fixture::new();
    let requests = populate_storage(&fixture);
    let host = fixture.path().parent().unwrap().to_owned();
    let pinned = requests[0].key.clone();
    let control = ManagedReviewControl::new().with_protected([pinned].into());
    ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &control,
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert!(host.join(requests[0].key.remote_id()).exists());
    assert!(!host.join(requests[1].key.remote_id()).exists());
    let survivors =
        requests.iter().filter(|request| host.join(request.key.remote_id()).exists()).count();
    assert_eq!(survivors, requests.len() - 1);
}

#[test]
fn symlinked_sandbox_entry_is_refused_not_followed() {
    let fixture = Fixture::new();
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let host = fixture.path().parent().unwrap().to_owned();
    symlink(&fixture.source, host.join(STORAGE_FIXTURE_REMOTE_ID.to_string())).unwrap();
    let calls = fixture.calls.load(Ordering::SeqCst);
    let result = ensure(
        &fixture.root,
        &storage_request(&fixture, 1),
        &ManagedReviewControl::new(),
        &|_, _, _| panic!("unsafe entry must refuse before fetching"),
    );
    assert_eq!(reason(result), Rejection::UnsafeDirectory);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), calls);
    assert!(Repository::open_bare(&fixture.source).unwrap().find_commit(fixture.next).is_ok());
    assert!(
        fs::symlink_metadata(host.join(STORAGE_FIXTURE_REMOTE_ID.to_string()))
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn all_leased_repositories_refuse_budget_until_a_lease_is_released() {
    use git_engine::managed_review::MAX_SANDBOX_REPOSITORIES;
    let fixture = Fixture::new();
    let requests = populate_storage(&fixture);
    let mut leases: Vec<_> = requests
        .iter()
        .map(|request| {
            open_managed_review_repository(&fixture.root, request, MAX_SANDBOX_BYTES).unwrap()
        })
        .collect();
    let calls = fixture.calls.load(Ordering::SeqCst);
    assert!(calls >= STORAGE_POPULATION_FLOOR);
    let request = storage_request(&fixture, MAX_SANDBOX_REPOSITORIES);
    let result = ensure(&fixture.root, &request, &ManagedReviewControl::new(), &|_, _, _| {
        panic!("all repositories are in use")
    });
    assert_eq!(reason(result), Rejection::OverBudget { resource: Budget::RepositoryCount });
    assert_eq!(fixture.calls.load(Ordering::SeqCst), calls);
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &request, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    drop(leases.pop().unwrap());
    ensure(&fixture.root, &request, &ManagedReviewControl::new(), &|repo, wanted, control| {
        fixture.fetch(repo, wanted, control)
    })
    .unwrap();
    assert_eq!(fixture.calls.load(Ordering::SeqCst), calls + 1);
}

#[test]
fn corrupt_tree_publication_preserves_previous_published_pair() {
    let fixture = Fixture::new();
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let mut next = fixture.request.clone();
    next.head = fixture.next;
    let refusal =
        ensure(&fixture.root, &next, &ManagedReviewControl::new(), &|repo, wanted, control| {
            fixture.fetch(repo, wanted, control)?;
            let source = Repository::open_bare(&fixture.source).unwrap();
            let tree = source.find_commit(next.head).unwrap().tree_id().to_string();
            const PREFIX_BYTES: usize = 2;
            let object =
                repo.path().join("objects").join(&tree[..PREFIX_BYTES]).join(&tree[PREFIX_BYTES..]);
            const WRITABLE_OBJECT_MODE: u32 = 0o644;
            fs::set_permissions(&object, fs::Permissions::from_mode(WRITABLE_OBJECT_MODE)).unwrap();
            fs::write(&object, b"corrupt tree").unwrap();
            Ok(())
        });
    assert!(matches!(reason(refusal), Rejection::MissingCommit | Rejection::CorruptRepository));
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
}
