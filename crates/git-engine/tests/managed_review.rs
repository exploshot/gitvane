#![cfg(all(unix, debug_assertions))]

use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier, Mutex,
    },
    time::{Duration, Instant},
};

use git2::{Oid, Repository, Signature};
use git_engine::{
    checked_review_file_diff,
    managed_review::{
        ensure_managed_review_repository_with_driver as ensure,
        managed_review_matching_fallback_refs, FETCH_DEPTH, MAX_FETCH_BYTES, MAX_FETCH_OBJECTS,
        MAX_OBJECT_BYTES, MAX_SANDBOX_BYTES,
    },
    open_managed_review_repository, ManagedReviewControl, ManagedReviewKey, ManagedReviewRemote,
    ManagedReviewRequest, ManagedReviewRoot,
};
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
    assert!(open_managed_review_repository(&fixture.root, &fixture.request).is_ok());
    assert!(open_managed_review_repository(&fixture.root, &next).is_ok());
}

#[test]
fn concurrent_requests_share_one_fetch() {
    let fixture = Arc::new(Fixture::new());
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..3 {
        let fixture = Arc::clone(&fixture);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            ensure(
                &fixture.root,
                &fixture.request,
                &ManagedReviewControl::new(),
                &|repo, wanted, control| {
                    std::thread::sleep(Duration::from_millis(50));
                    fixture.fetch(repo, wanted, control)
                },
            )
            .unwrap()
        }));
    }
    barrier.wait();
    let leases: Vec<_> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();
    assert!(leases.len() >= 3);
    assert!(leases.iter().all(|lease| lease.path() == fixture.path()));
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn interrupted_fetch_is_not_reported_ready() {
    let fixture = Fixture::new();
    let control = ManagedReviewControl::new();
    let error = ensure(&fixture.root, &fixture.request, &control, &|repo, wanted, control| {
        fixture.fetch(repo, wanted, control)?;
        control.cancel();
        control.check()
    })
    .expect_err("interrupted generation");
    assert!(matches!(error, Error::ReviewRepository { reason: Rejection::Interrupted }));
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request)),
        Rejection::MissingCommit
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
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
        reason(open_managed_review_repository(&restarted, &fixture.request)),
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
fn fetch_budget_excess_is_typed_refusal() {
    let fixture = Fixture::new();
    let mut refusals = Vec::new();
    for (bytes, objects, resource) in [
        (MAX_FETCH_BYTES + 1, 1, Budget::TransferBytes),
        (1, MAX_FETCH_OBJECTS + 1, Budget::ObjectCount),
    ] {
        let outcome = ensure(
            &fixture.root,
            &fixture.request,
            &ManagedReviewControl::new(),
            &|_, _, control| control.check_progress(bytes, objects),
        );
        let refusal = reason(outcome);
        assert_eq!(refusal, Rejection::OverBudget { resource });
        refusals.push(refusal);
    }
    let oversized = Repository::open_bare(&fixture.source).unwrap();
    let huge = commit(&oversized, &"x".repeat(MAX_OBJECT_BYTES + 1), None);
    let mut request = fixture.request.clone();
    request.head = huge;
    refusals.push(reason(ensure(
        &fixture.root,
        &request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )));
    assert_eq!(refusals[2], Rejection::OverBudget { resource: Budget::ObjectBytes });
    assert!(refusals.len() >= 3);
    assert!(refusals.iter().all(|refusal| matches!(refusal, Rejection::OverBudget { .. })));
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request)),
        Rejection::MissingCommit
    );
}

#[test]
fn callback_deadline_aborts_before_publication_and_unlocks() {
    let fixture = Fixture::new();
    let control = ManagedReviewControl::with_deadline(Instant::now() + Duration::from_millis(50));
    let error = ensure(&fixture.root, &fixture.request, &control, &|_, _, control| {
        std::thread::sleep(Duration::from_millis(75));
        control.check_progress(1, 1)
    })
    .expect_err("deadline");
    assert!(matches!(error, Error::ReviewRepository { reason: Rejection::DeadlineExceeded }));
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request)),
        Rejection::MissingCommit
    );
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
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
        "https://github.com:8443/owner/repo.git",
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
        reason(open_managed_review_repository(&fixture.root, &fixture.request)),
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
fn root_budget_includes_staging() {
    let fixture = Fixture::new();
    let occupied = fixture.app.join("review-sandboxes-v1/occupied");
    let file = fs::File::create(&occupied).unwrap();
    file.set_len(MAX_SANDBOX_BYTES - 1).unwrap();
    let error =
        ensure(&fixture.root, &fixture.request, &ManagedReviewControl::new(), &|_, _, _| {
            panic!("reservation must refuse before fetch")
        });
    assert_eq!(reason(error), Rejection::OverBudget { resource: Budget::DiskBytes });
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    assert!(fs::metadata(occupied).unwrap().len() > 0);
}

#[test]
fn shared_subtree_depth_is_bounded() {
    let fixture = Fixture::new();
    let source = Repository::open_bare(&fixture.source).unwrap();
    let tree = source.find_commit(fixture.request.head).unwrap().tree_id();
    let mut child = tree;
    let mut generated = 0;
    for _ in 0..git_engine::managed_review::MAX_TREE_DEPTH {
        let mut builder = source.treebuilder(None).unwrap();
        builder.insert("nested", child, 0o040000).unwrap();
        child = builder.write().unwrap();
        generated += 1;
    }
    let mut root = source.treebuilder(None).unwrap();
    root.insert("a-deep", child, 0o040000).unwrap();
    root.insert("z-shared-shallow", tree, 0o040000).unwrap();
    let root_oid = root.write().unwrap();
    let root = source.find_tree(root_oid).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    let head = source.commit(None, &signature, &signature, "deep", &root, &[]).unwrap();
    assert!(generated >= 64);
    let mut request = fixture.request.clone();
    request.head = head;
    let outcome =
        ensure(&fixture.root, &request, &ManagedReviewControl::new(), &|destination, _, _| {
            let odb = source.odb().unwrap();
            let mut copied = 0;
            odb.foreach(|oid| {
                copy_object(&source, destination, *oid);
                copied += 1;
                true
            })
            .unwrap();
            assert!(copied >= 70);
            Ok(())
        });
    assert_eq!(reason(outcome), Rejection::OverBudget { resource: Budget::TreeDepth });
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
    assert!(open_managed_review_repository(&fixture.root, &fixture.request).is_ok());
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &next)),
        Rejection::MissingCommit
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn stalled_repository_does_not_block_another_repository() {
    const CHANNEL_TIMEOUT: Duration = Duration::from_secs(10);
    const INDEPENDENT_FETCH_DEADLINE: Duration = Duration::from_secs(2);
    let fixture = Arc::new(Fixture::new());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let first = Arc::clone(&fixture);
    let worker = std::thread::spawn(move || {
        ensure(
            &first.root,
            &first.request,
            &ManagedReviewControl::new(),
            &|repo, wanted, control| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(CHANNEL_TIMEOUT).unwrap();
                first.fetch(repo, wanted, control)
            },
        )
    });
    entered_rx.recv_timeout(CHANNEL_TIMEOUT).unwrap();
    let mut other = fixture.request.clone();
    other.key = ManagedReviewKey::parse("github.com", "456").unwrap();
    let result = ensure(
        &fixture.root,
        &other,
        &ManagedReviewControl::with_deadline(Instant::now() + INDEPENDENT_FETCH_DEADLINE),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    );
    release_tx.send(()).unwrap();
    worker.join().unwrap().unwrap();
    assert!(result.is_ok());
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn pack_rollback_attempts_every_unlink_and_preserves_original_error() {
    use git_engine::managed_review::managed_review_finish_pack_install;

    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("blocked.pack")).unwrap();
    fs::write(temp.path().join("removable.idx"), b"index").unwrap();
    let installed = vec!["blocked.pack".to_owned(), "removable.idx".to_owned()];
    let mut attempted = Vec::new();
    let result = managed_review_finish_pack_install(
        Err(Error::ReviewRepository { reason: Rejection::CorruptRepository }),
        &installed,
        |name| {
            attempted.push(name.to_owned());
            fs::remove_file(temp.path().join(name))
                .map_err(|_| Error::ReviewRepository { reason: Rejection::StorageUnavailable })
        },
    );
    assert!(attempted.len() >= 2);
    assert_eq!(attempted, installed);
    assert_eq!(reason(result), Rejection::CorruptRepository);
    assert!(temp.path().join("blocked.pack").is_dir());
    assert!(!temp.path().join("removable.idx").exists());
}

#[test]
fn first_advertisement_rejects_excessive_ref_count_and_name_bytes() {
    use git_engine::managed_review::managed_review_check_advertisement;

    const EXCESSIVE_REF_COUNT: usize = 100_001;
    const EXCESSIVE_REF_BYTES: usize = 1025;
    let names: Vec<_> =
        (0..EXCESSIVE_REF_COUNT).map(|index| format!("refs/heads/branch-{index}")).collect();
    assert!(names.len() >= 100_000);
    assert_eq!(
        reason(managed_review_check_advertisement(&names)),
        Rejection::OverBudget { resource: Budget::ObjectCount }
    );
    let oversized = vec!["x".repeat(EXCESSIVE_REF_BYTES)];
    assert!(!oversized.is_empty());
    assert_eq!(reason(managed_review_check_advertisement(&oversized)), Rejection::InvalidLocator);
    assert!(managed_review_check_advertisement(&names[..1]).is_ok());
}
