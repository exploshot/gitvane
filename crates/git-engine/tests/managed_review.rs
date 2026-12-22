#![cfg(all(unix, debug_assertions))]

use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use git_engine::{
    ManagedReviewControl, ManagedReviewKey, ManagedReviewRemote, ManagedReviewRequest,
    ManagedReviewRoot, checked_review_file_diff,
    managed_review::{
        FETCH_DEPTH, MAX_FETCH_BYTES, MAX_FETCH_OBJECTS, MAX_OBJECT_BYTES, MAX_SANDBOX_BYTES,
        ensure_managed_review_repository_with_driver as ensure, managed_review_account_copy_bytes,
        managed_review_copy_commit_with_budget, managed_review_full_scan_count,
        managed_review_matching_fallback_refs, managed_review_pair_verification_count,
        managed_review_stat_count, managed_review_usage_stat_count, managed_review_waiter_count,
    },
    open_managed_review_repository,
};
use git2::{Direction, Oid, RemoteCallbacks, RemoteRedirect, Repository, Signature};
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
        Self::with_base_files(1)
    }
    fn with_base_files(base_files: usize) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        fs::create_dir(&app).unwrap();
        let source = temp.path().join("fixture.git");
        let repo = Repository::init_bare(&source).unwrap();
        let base = if base_files == 1 {
            commit(&repo, "base\n", None)
        } else {
            commit_with_files(&repo, "base\n", base_files)
        };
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
fn commit_with_files(repo: &Repository, text: &str, count: usize) -> Oid {
    let mut builder = repo.treebuilder(None).unwrap();
    for index in 0..count {
        let blob = repo.blob(format!("{text}{index}").as_bytes()).unwrap();
        builder.insert(format!("file-{index}.txt"), blob, 0o100644).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(None, &signature, &signature, text, &tree, &[]).unwrap()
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
fn copied_object_count_does_not_increase_usage_scans() {
    const BASE_FILES: usize = 128;
    let fixture = Fixture::with_base_files(BASE_FILES);
    let source = Repository::open_bare(&fixture.source).unwrap();
    let destination = Repository::init_bare(fixture._temp.path().join("copy.git")).unwrap();
    let base = source.find_commit(fixture.request.base).unwrap();
    let file_count = base.tree().unwrap().len();
    assert_eq!(file_count, BASE_FILES);
    let before = managed_review_full_scan_count();
    managed_review_copy_commit_with_budget(
        &source,
        &destination,
        fixture.request.base,
        0,
        TEST_BUDGET_BYTES,
    )
    .unwrap();
    let scans = managed_review_full_scan_count() - before;
    let mut copied = 0;
    destination
        .odb()
        .unwrap()
        .foreach(|_| {
            copied += 1;
            true
        })
        .unwrap();
    assert_eq!(copied, file_count + 2);
    assert!(copied > 2);
    assert_eq!(scans, 0);
}

#[test]
fn copied_object_accounting_refuses_first_byte_over_quota() {
    assert_eq!(
        managed_review_account_copy_bytes(TEST_BUDGET_BYTES - 1, 1, TEST_BUDGET_BYTES).unwrap(),
        TEST_BUDGET_BYTES
    );
    assert_eq!(
        reason(managed_review_account_copy_bytes(TEST_BUDGET_BYTES - 1, 2, TEST_BUDGET_BYTES)),
        Rejection::OverBudget { resource: Budget::DiskBytes }
    );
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
fn concurrent_requests_share_one_fetch() {
    const CONTENDERS: usize = 3;
    const WAITERS: usize = CONTENDERS - 1;
    const WAITER_HANG_GUARD: Duration = Duration::from_secs(30);
    let fixture = Arc::new(Fixture::new());
    let (entered_sender, entered_receiver) = std::sync::mpsc::channel();
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    let release_receiver = Arc::new(Mutex::new(release_receiver));
    let mut handles = Vec::new();
    for _ in 0..CONTENDERS {
        let fixture = Arc::clone(&fixture);
        let entered_sender = entered_sender.clone();
        let release_receiver = Arc::clone(&release_receiver);
        handles.push(std::thread::spawn(move || {
            ensure(
                &fixture.root,
                &fixture.request,
                &ManagedReviewControl::new(),
                &|repo, wanted, control| {
                    entered_sender.send(()).unwrap();
                    release_receiver.lock().unwrap().recv_timeout(WAITER_HANG_GUARD).unwrap();
                    fixture.fetch(repo, wanted, control)
                },
            )
            .unwrap()
        }));
    }
    entered_receiver.recv_timeout(WAITER_HANG_GUARD).unwrap();
    let deadline = Instant::now() + WAITER_HANG_GUARD;
    while managed_review_waiter_count(&fixture.root, &fixture.request).unwrap() != WAITERS {
        assert!(Instant::now() < deadline, "managed-review contenders did not enter the flight");
        std::thread::yield_now();
    }
    release_sender.send(()).unwrap();
    let leases: Vec<_> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();
    assert_eq!(leases.len(), CONTENDERS);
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
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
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
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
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
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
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
fn third_concurrent_preparation_is_refused() {
    use git_engine::managed_review::MAX_ACTIVE_PREPARATIONS;
    let fixture = Arc::new(Fixture::new());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let mut workers = Vec::new();
    let mut releases = Vec::new();
    for index in 0..MAX_ACTIVE_PREPARATIONS {
        let worker_fixture = Arc::clone(&fixture);
        let entered = entered_tx.clone();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        releases.push(release_tx);
        workers.push(std::thread::spawn(move || {
            ensure(
                &worker_fixture.root,
                &storage_request(&worker_fixture, index),
                &ManagedReviewControl::new(),
                &|repo, wanted, control| {
                    entered.send(()).unwrap();
                    release_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
                    worker_fixture.fetch(repo, wanted, control)
                },
            )
        }));
        entered_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
    }
    let result = ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_ACTIVE_PREPARATIONS),
        &ManagedReviewControl::new(),
        &|_, _, _| panic!("reservation must refuse before fetch"),
    );
    for release in releases {
        release.send(()).unwrap();
    }
    let mut completed = 0_usize;
    for worker in workers {
        worker.join().unwrap().unwrap();
        completed += 1;
    }
    assert!(completed >= 2);
    assert_eq!(reason(result), Rejection::OverBudget { resource: Budget::ConcurrentPreparations });
    assert_eq!(fixture.calls.load(Ordering::SeqCst), MAX_ACTIVE_PREPARATIONS);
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
    assert!(
        open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).is_ok()
    );
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn stalled_repository_does_not_block_another_repository() {
    const CHANNEL_TIMEOUT: Duration = Duration::from_secs(30);
    const INDEPENDENT_FETCH_DEADLINE: Duration = Duration::from_secs(CHANNEL_TIMEOUT.as_secs() / 2);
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
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn active_preparations_are_counted_before_fetch_starts() {
    use git_engine::managed_review::managed_review_set_pre_stage_hook;

    struct HookReset;
    impl Drop for HookReset {
        fn drop(&mut self) {
            let _ = managed_review_set_pre_stage_hook(None);
        }
    }

    let _hook_reset = HookReset;
    let (observed_tx, observed_rx) = std::sync::mpsc::channel();
    const FIRST_INDEX: usize = 900001;
    const SECOND_INDEX: usize = 900002;
    const THIRD_INDEX: usize = 900003;
    let first_remote_id = (STORAGE_FIXTURE_REMOTE_ID + FIRST_INDEX).to_string();
    let second_remote_id = (STORAGE_FIXTURE_REMOTE_ID + SECOND_INDEX).to_string();
    let expected_first = first_remote_id.clone();
    let expected_second = second_remote_id.clone();
    managed_review_set_pre_stage_hook(Some(Arc::new(move |root, key| {
        if key.remote_id() != first_remote_id && key.remote_id() != second_remote_id {
            return;
        }
        let stage_exists =
            git_engine::managed_review::managed_review_stage_exists(root, key).unwrap();
        let root_lock_available =
            git_engine::managed_review::managed_review_root_lock_available(root).unwrap();
        observed_tx.send((key.remote_id().to_owned(), stage_exists, root_lock_available)).unwrap();
    })))
    .unwrap();
    let fixture = Arc::new(Fixture::new());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let first = Arc::clone(&fixture);
    let first_release = Arc::clone(&release_rx);
    let first_entered = entered_tx.clone();
    let first_worker = std::thread::spawn(move || {
        let request = storage_request(&first, FIRST_INDEX);
        ensure(&first.root, &request, &ManagedReviewControl::new(), &|repo, wanted, control| {
            first_entered.send(()).unwrap();
            first_release.lock().unwrap().recv().unwrap();
            first.fetch(repo, wanted, control)
        })
    });
    let second = Arc::clone(&fixture);
    let second_release = Arc::clone(&release_rx);
    let second_entered = entered_tx;
    let second_worker = std::thread::spawn(move || {
        let request = storage_request(&second, SECOND_INDEX);
        ensure(&second.root, &request, &ManagedReviewControl::new(), &|repo, wanted, control| {
            second_entered.send(()).unwrap();
            second_release.lock().unwrap().recv().unwrap();
            second.fetch(repo, wanted, control)
        })
    });
    let mut observed = [
        observed_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap(),
        observed_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap(),
    ];
    observed.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(observed[0].0, expected_first);
    assert_eq!(observed[1].0, expected_second);
    assert!(
        observed.iter().all(|(_, stage_exists, root_lock_available)| {
            *stage_exists && !*root_lock_available
        })
    );
    let third = Arc::clone(&fixture);
    let third_called = Arc::new(AtomicUsize::new(0));
    let third_called_in_driver = Arc::clone(&third_called);
    let third_worker = std::thread::spawn(move || {
        let request = storage_request(&third, THIRD_INDEX);
        ensure(&third.root, &request, &ManagedReviewControl::new(), &|repo, wanted, control| {
            third_called_in_driver.fetch_add(1, Ordering::SeqCst);
            third.fetch(repo, wanted, control)
        })
    });
    let third_result = third_worker.join().unwrap();
    assert_eq!(
        reason(third_result),
        Rejection::OverBudget { resource: Budget::ConcurrentPreparations }
    );
    assert_eq!(third_called.load(Ordering::SeqCst), 0);
    entered_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
    entered_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
    release_tx.send(()).unwrap();
    release_tx.send(()).unwrap();
    first_worker.join().unwrap().unwrap();
    second_worker.join().unwrap().unwrap();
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
    assert!(fs::read_dir(temp.path()).unwrap().count() > 0);
    assert_eq!(attempted, installed);
    assert_eq!(reason(result), Rejection::CorruptRepository);
    assert!(temp.path().join("blocked.pack").is_dir());
    assert!(!temp.path().join("removable.idx").exists());
}

#[test]
fn first_advertisement_rejects_excessive_ref_count_and_name_bytes() {
    use syn::visit::Visit;
    #[derive(Default)]
    struct DownloadBoundary {
        depth: usize,
        downloads: usize,
        unguarded: usize,
    }
    impl<'ast> Visit<'ast> for DownloadBoundary {
        fn visit_expr_call(&mut self, expression: &'ast syn::ExprCall) {
            let guarded = matches!(expression.func.as_ref(), syn::Expr::Path(path)
                if path.path.is_ident("download_after_advertisement"));
            if matches!(expression.func.as_ref(), syn::Expr::Path(path)
                if path.path.is_ident("download_and_disconnect"))
            {
                self.downloads += 1;
                self.unguarded += usize::from(self.depth == 0);
            }
            self.depth += usize::from(guarded);
            syn::visit::visit_expr_call(self, expression);
            self.depth -= usize::from(guarded);
        }
        fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
            if expression.method == "download" {
                self.downloads += 1;
                self.unguarded += usize::from(self.depth == 0);
            }
            syn::visit::visit_expr_method_call(self, expression);
        }
    }
    let parsed = syn::parse_file(include_str!("../src/managed_review.rs")).unwrap();
    let fetch = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "fetch" => Some(function),
            _ => None,
        })
        .expect("production fetch function");
    let mut boundary = DownloadBoundary::default();
    boundary.visit_item_fn(fetch);
    assert!(boundary.downloads > 0);
    assert_eq!(boundary.unguarded, 0);
    use git_engine::managed_review::{
        MAX_ADVERTISED_REFS, MAX_REF_BYTES, managed_review_download_after_advertisement,
    };
    let normal_fixture = Fixture::new();
    let normal = vec![("refs/heads/main".to_owned(), normal_fixture.request.base)];
    let result = ensure(
        &normal_fixture.root,
        &normal_fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| {
            managed_review_download_after_advertisement(&normal, || {
                normal_fixture.fetch(repo, wanted, control)
            })
        },
    );
    assert!(result.is_ok());
    assert_eq!(normal_fixture.calls.load(Ordering::SeqCst), 1);
    let fixture = Fixture::new();
    let advertised: Vec<_> = (0..=MAX_ADVERTISED_REFS)
        .map(|index| (format!("refs/heads/branch-{index}"), fixture.request.base))
        .collect();
    let result = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| {
            managed_review_download_after_advertisement(&advertised, || {
                fixture.fetch(repo, wanted, control)
            })
        },
    );
    assert_eq!(reason(result), Rejection::OverBudget { resource: Budget::ObjectCount });
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    let oversized = vec![("x".repeat(MAX_REF_BYTES + 1), fixture.request.base)];
    let result = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| {
            managed_review_download_after_advertisement(&oversized, || {
                fixture.fetch(repo, wanted, control)
            })
        },
    );
    assert_eq!(reason(result), Rejection::InvalidLocator);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
}

#[test]
fn vendor_advertisement_limits_bound_connect_receive() {
    fn packet(value: &[u8]) -> Vec<u8> {
        let length = value.len() + 4;
        let mut packet = format!("{length:04x}").into_bytes();
        packet.extend_from_slice(value);
        packet
    }
    fn response(ref_count: usize) -> Vec<u8> {
        let mut body = b"001e# service=git-upload-pack\n0000".to_vec();
        for index in 0..ref_count {
            let value = format!("{} refs/heads/branch-{index}\0report-status\n", "0".repeat(40));
            body.extend(packet(value.as_bytes()));
        }
        body.extend_from_slice(b"0000");
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut response = header.into_bytes();
        response.extend(body);
        response
    }
    fn remote_with_response(ref_count: usize) -> (TempDir, git2::Remote<'static>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let response = response(ref_count);
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(&response);
        });
        let temp = TempDir::new().unwrap();
        let repo = Box::leak(Box::new(Repository::init(temp.path()).unwrap()));
        let url = format!("http://{address}/repo.git");
        let remote = repo.remote_anonymous(&url).unwrap();
        (temp, remote)
    }

    let (_normal_temp, mut normal) = remote_with_response(1);
    normal.set_advertisement_limits(1024, 2).unwrap();
    let connection = normal
        .connect_auth_with_checkpoint(
            Direction::Fetch,
            Box::new(RemoteCallbacks::new()),
            git2::ProxyOptions::new(),
            RemoteRedirect::None,
            || true,
        )
        .unwrap();
    assert_eq!(connection.list().unwrap().len(), 1);
    drop(connection);

    let (_oversized_temp, mut oversized) = remote_with_response(8);
    oversized.set_advertisement_limits(128, 100).unwrap();
    let result = oversized.connect_auth_with_checkpoint(
        Direction::Fetch,
        Box::new(RemoteCallbacks::new()),
        git2::ProxyOptions::new(),
        RemoteRedirect::None,
        || true,
    );
    assert!(result.is_err());
}

const TEST_BUDGET_BYTES: u64 = 512 * 1024 * 1024;
const STORAGE_FIXTURE_REMOTE_ID: usize = 1000;
const STORAGE_POPULATION_FLOOR: usize = 3;
const STORAGE_CHANNEL_TIMEOUT: Duration = Duration::from_secs(10);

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
fn eviction_skips_an_in_flight_repository() {
    use git_engine::managed_review::{MAX_SANDBOX_REPOSITORIES, with_managed_review_repository};
    let fixture = Arc::new(Fixture::new());
    let requests = populate_storage(&fixture);
    let protected = requests[0].clone();
    let protected_path = fixture.path().parent().unwrap().join(protected.key.remote_id());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker_fixture = Arc::clone(&fixture);
    let worker = std::thread::spawn(move || {
        with_managed_review_repository(
            &worker_fixture.root,
            &protected,
            false,
            MAX_SANDBOX_BYTES,
            |_| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
                Ok(())
            },
        )
    });
    entered_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
    let result = ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    );
    let protected_exists = protected_path.exists();
    release_tx.send(()).unwrap();
    worker.join().unwrap().unwrap();
    result.unwrap();
    assert!(protected_exists);
    assert!(!fixture.path().parent().unwrap().join(requests[1].key.remote_id()).exists());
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
fn all_pinned_over_budget_is_a_quota_error_and_deletes_nothing() {
    use git_engine::managed_review::MAX_SANDBOX_REPOSITORIES;
    let fixture = Fixture::new();
    let requests = populate_storage(&fixture);
    let host = fixture.path().parent().unwrap().to_owned();
    let control = ManagedReviewControl::new()
        .with_protected(requests.iter().map(|request| request.key.clone()).collect());
    let result = ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &control,
        &|_, _, _| panic!("a pinned quota refusal must not fetch"),
    );
    assert_eq!(reason(result), Rejection::PinnedQuotaExceeded);
    let survivors =
        requests.iter().filter(|request| host.join(request.key.remote_id()).exists()).count();
    assert_eq!(survivors, requests.len());
    assert!(survivors >= STORAGE_POPULATION_FLOOR);
}

#[test]
fn eviction_uses_last_successful_analysis_not_fetch_order() {
    use git_engine::managed_review::{MAX_SANDBOX_REPOSITORIES, with_managed_review_repository};
    let fixture = Fixture::new();
    let requests = populate_storage(&fixture);
    with_managed_review_repository(&fixture.root, &requests[0], true, MAX_SANDBOX_BYTES, |path| {
        let diff = checked_review_file_diff(
            path.to_str().unwrap(),
            &fixture.request.base.to_string(),
            &fixture.request.head.to_string(),
            "file.txt",
            None,
            &|| Ok(()),
        )?;
        assert!(diff.is_some());
        Ok(())
    })
    .unwrap();
    ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert!(fixture.path().parent().unwrap().join(requests[0].key.remote_id()).exists());
    assert!(!fixture.path().parent().unwrap().join(requests[1].key.remote_id()).exists());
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
fn over_budget_yields_typed_refusal_never_success() {
    let fixture = Fixture::new();
    let result = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new().with_sandbox_quota(TEST_BUDGET_BYTES),
        &|repo, wanted, control| {
            fixture.fetch(repo, wanted, control)?;
            fs::File::create(repo.path().join("oversized-fixture"))
                .unwrap()
                .set_len(TEST_BUDGET_BYTES + 1)
                .unwrap();
            Ok(())
        },
    );
    assert_eq!(reason(result), Rejection::OverBudget { resource: Budget::DiskBytes });
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    assert!(!fixture.path().with_extension("staging").exists());
}

#[test]
fn fetch_progress_crossing_the_stage_share_is_refused_while_fetching() {
    let fixture = Fixture::new();
    let quota = MAX_FETCH_BYTES as u64;
    let result = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new().with_sandbox_quota(quota),
        &|_, _, control| control.check_progress(MAX_FETCH_BYTES / 2 + 1, 1),
    );
    assert_eq!(reason(result), Rejection::OverBudget { resource: Budget::DiskBytes });
    assert!(!fixture.path().with_extension("staging").exists());
}

#[test]
fn failed_analysis_does_not_refresh_eviction_recency() {
    use git_engine::managed_review::{MAX_SANDBOX_REPOSITORIES, with_managed_review_repository};
    let fixture = Fixture::new();
    let requests = populate_storage(&fixture);
    let result: Result<()> = with_managed_review_repository(
        &fixture.root,
        &requests[0],
        true,
        MAX_SANDBOX_BYTES,
        |_| Err(Error::ReviewRepository { reason: Rejection::Interrupted }),
    );
    assert_eq!(reason(result), Rejection::Interrupted);
    ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert!(!fixture.path().parent().unwrap().join(requests[0].key.remote_id()).exists());
}

#[test]
fn eviction_skips_a_fetch_in_flight() {
    use git_engine::managed_review::MAX_SANDBOX_REPOSITORIES;
    let fixture = Arc::new(Fixture::new());
    let requests = populate_storage(&fixture);
    let mut protected = requests[0].clone();
    protected.head = fixture.next;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker_fixture = Arc::clone(&fixture);
    let worker = std::thread::spawn(move || {
        ensure(
            &worker_fixture.root,
            &protected,
            &ManagedReviewControl::new(),
            &|repo, wanted, control| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
                worker_fixture.fetch(repo, wanted, control)
            },
        )
    });
    entered_rx.recv_timeout(STORAGE_CHANNEL_TIMEOUT).unwrap();
    let result = ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    );
    let protected_exists =
        fixture.path().parent().unwrap().join(requests[0].key.remote_id()).exists();
    release_tx.send(()).unwrap();
    worker.join().unwrap().unwrap();
    result.unwrap();
    assert!(protected_exists);
    assert!(!fixture.path().parent().unwrap().join(requests[1].key.remote_id()).exists());
}

#[test]
fn byte_budget_evicts_oldest_repository_before_fetching() {
    const BYTE_BUDGET_FIXTURE_REPOSITORIES: usize = 12;
    let fixture = Fixture::new();
    for index in 0..BYTE_BUDGET_FIXTURE_REPOSITORIES {
        ensure(
            &fixture.root,
            &storage_request(&fixture, index),
            &ManagedReviewControl::new(),
            &|repo, wanted, control| fixture.fetch(repo, wanted, control),
        )
        .unwrap();
    }
    let host = fixture.path().parent().unwrap().to_owned();
    let mut population = 0;
    for entry in fs::read_dir(&host).unwrap() {
        let entry = entry.unwrap();
        fs::File::create(entry.path().join("budget-fixture"))
            .unwrap()
            .set_len(TEST_BUDGET_BYTES / 2)
            .unwrap();
        population += 1;
    }
    assert!(population >= STORAGE_POPULATION_FLOOR);
    assert!(population as u64 * (TEST_BUDGET_BYTES / 2) < MAX_SANDBOX_BYTES);
    ensure(
        &fixture.root,
        &storage_request(&fixture, BYTE_BUDGET_FIXTURE_REPOSITORIES),
        &ManagedReviewControl::new().with_sandbox_quota(TEST_BUDGET_BYTES),
        &|repo, wanted, control| {
            assert!(!host.join(STORAGE_FIXTURE_REMOTE_ID.to_string()).exists());
            fixture.fetch(repo, wanted, control)
        },
    )
    .unwrap();
    assert!(fs::read_dir(&host).unwrap().count() < population);
}

#[test]
fn incomplete_pack_install_never_opens_as_ready() {
    let fixture = Fixture::new();
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    fs::write(fixture.path().join("gitvane-pack-install-incomplete"), b"").unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::CorruptRepository
    );
}

#[test]
fn preparation_panic_has_a_distinct_failure() {
    let fixture = Fixture::new();
    let driver = |_: &Repository, _: &[Oid], _: &ManagedReviewControl| -> Result<()> {
        panic!("fixture preparation panic")
    };
    let result = ensure(&fixture.root, &fixture.request, &ManagedReviewControl::new(), &driver);
    assert!(matches!(
        result,
        Err(Error::ReviewRepository { reason: Rejection::PreparationPanicked })
    ));
}

#[test]
fn analysis_lease_blocks_eviction_between_git_operations() {
    use git_engine::managed_review::MAX_SANDBOX_REPOSITORIES;
    let fixture = Fixture::new();
    let requests = populate_storage(&fixture);
    let lease =
        open_managed_review_repository(&fixture.root, &requests[0], MAX_SANDBOX_BYTES).unwrap();
    ensure(
        &fixture.root,
        &storage_request(&fixture, MAX_SANDBOX_REPOSITORIES),
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert!(lease.path().exists());
    assert!(!fixture.path().parent().unwrap().join(requests[1].key.remote_id()).exists());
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
fn card_read_does_not_scan_repository_disk_usage() {
    const POPULATIONS: [usize; 2] = [1, 1983];
    let counts = POPULATIONS.map(|base_files| {
        let fixture = Fixture::with_base_files(base_files);
        let lease = ensure(
            &fixture.root,
            &fixture.request,
            &ManagedReviewControl::new(),
            &|repo, wanted, control| fixture.fetch(repo, wanted, control),
        )
        .unwrap();
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        const FANOUT_COUNT: usize = 256;
        const FIXED_OBJECT_DIRECTORIES: usize = 2;
        let objects = lease.path().join("objects");
        for prefix in 0..FANOUT_COUNT {
            fs::create_dir_all(objects.join(format!("{prefix:02x}"))).unwrap();
        }
        let repo = Repository::open_bare(lease.path()).unwrap();
        for index in 0..base_files {
            repo.blob(format!("loose-card-stat-fixture-{index}").as_bytes()).unwrap();
        }
        let loose_count: usize = (0..FANOUT_COUNT)
            .map(|prefix| fs::read_dir(objects.join(format!("{prefix:02x}"))).unwrap().count())
            .sum();
        assert_eq!(loose_count, base_files);
        let pack_files = fs::read_dir(objects.join("pack")).unwrap().count();
        assert!(pack_files >= 2);
        let entries = lease.path().join("objects/info");
        for index in 0..base_files {
            fs::write(entries.join(format!("card-stat-fixture-{index}")), b"fixture").unwrap();
        }
        assert_eq!(fs::read_dir(&entries).unwrap().count(), base_files);
        let preparation_stats = managed_review_stat_count();
        git_engine::managed_review::with_managed_review_repository(
            &fixture.root,
            &fixture.request,
            true,
            MAX_SANDBOX_BYTES,
            |_| Ok(()),
        )
        .unwrap();
        assert!(managed_review_stat_count() - preparation_stats >= base_files);
        let before = managed_review_full_scan_count();
        let stats_before = managed_review_stat_count();
        let usage_stats_before = managed_review_usage_stat_count();
        let opened =
            open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)
                .unwrap();
        assert_eq!(opened.path(), lease.path());
        let diff = git_engine::managed_review::with_managed_review_repository(
            &fixture.root,
            &fixture.request,
            false,
            MAX_SANDBOX_BYTES,
            |path| {
                checked_review_file_diff(
                    path.to_str().unwrap(),
                    &fixture.request.base.to_string(),
                    &fixture.request.head.to_string(),
                    "file.txt",
                    None,
                    &|| Ok(()),
                )
            },
        )
        .unwrap();
        assert!(diff.is_some());
        assert_eq!(managed_review_full_scan_count() - before, 0);
        const CARD_READS: usize = 2;
        assert_eq!(
            managed_review_usage_stat_count() - usage_stats_before,
            CARD_READS * (FIXED_OBJECT_DIRECTORIES + FANOUT_COUNT + pack_files)
        );
        managed_review_stat_count() - stats_before
    });
    assert!(counts[0] > 0, "stat instrumentation must observe managed card reads");
    assert_eq!(counts[0], counts[1], "card stat counts must not scale with repository size");
}

#[test]
fn managed_read_checks_cancellation_after_acquiring_root_lock() {
    use git_engine::managed_review::{
        managed_review_root_lock_available, with_managed_review_repository_controlled,
    };
    let fixture = Fixture::new();
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert!(lease.path().is_dir());
    let root = fixture.root.clone();
    let checks = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&checks);
    let control = ManagedReviewControl::with_checkpoint(Arc::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
        if !managed_review_root_lock_available(&root)? {
            return Err(Error::ReviewRepository { reason: Rejection::Interrupted });
        }
        Ok(())
    }));
    let result = with_managed_review_repository_controlled(
        &fixture.root,
        &fixture.request,
        false,
        &control,
        |_| panic!("cancelled resolution must not run the card projection"),
    );
    assert_eq!(reason::<()>(result), Rejection::Interrupted);
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert!(managed_review_root_lock_available(&fixture.root).unwrap());
}

#[test]
fn card_read_refuses_repository_that_grew_past_disk_budget() {
    let fixture = Fixture::new();
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let oversized = fs::File::create(lease.path().join("objects/pack/oversized.pack")).unwrap();
    oversized.set_len(MAX_SANDBOX_BYTES + 1).unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::OverBudget { resource: Budget::DiskBytes }
    );
}

#[test]
fn card_read_refuses_existing_pack_file_growth_without_directory_change() {
    let fixture = Fixture::new();
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let pack = lease.path().join("objects/pack");
    let pack_files: Vec<_> = fs::read_dir(&pack)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "pack"))
        .collect();
    assert_eq!(pack_files.len(), 1);
    let oversized = fs::OpenOptions::new().write(true).open(&pack_files[0]).unwrap();
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    let modified = oversized.metadata().unwrap().modified().unwrap();
    let length = oversized.metadata().unwrap().len();
    let scans = managed_review_full_scan_count();
    oversized
        .set_times(fs::FileTimes::new().set_modified(modified + Duration::from_secs(1)))
        .unwrap();
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    assert_eq!(managed_review_full_scan_count(), scans + 1);
    assert_eq!(oversized.metadata().unwrap().len(), length);
    let before = fs::metadata(&pack).unwrap().modified().unwrap();
    oversized.set_len(MAX_SANDBOX_BYTES + 1).unwrap();
    assert_eq!(fs::metadata(&pack).unwrap().modified().unwrap(), before);
    let scans = managed_review_full_scan_count();
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES)),
        Rejection::OverBudget { resource: Budget::DiskBytes }
    );
    assert_eq!(managed_review_full_scan_count(), scans + 1);
}

#[test]
fn card_diff_refuses_missing_commit_without_reverifying_published_pair() {
    let fixture = Fixture::new();
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let pack = lease.path().join("objects/pack");
    let files: Vec<_> = fs::read_dir(&pack).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert!(files.len() >= 2);
    for file in files {
        fs::remove_file(file).unwrap();
    }
    let repo = Repository::open_bare(lease.path()).unwrap();
    let references: Vec<_> = repo
        .references_glob("refs/gitvane/review/*/*/*")
        .unwrap()
        .map(|reference| reference.unwrap().target().unwrap())
        .collect();
    assert!(references.contains(&fixture.request.base));
    assert!(references.contains(&fixture.request.head));
    assert!(repo.find_commit(fixture.request.head).is_err());
    let before = managed_review_pair_verification_count();
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    assert!(
        checked_review_file_diff(
            lease.path().to_str().unwrap(),
            &fixture.request.base.to_string(),
            &fixture.request.head.to_string(),
            "file.txt",
            None,
            &|| Ok(()),
        )
        .is_err()
    );
    assert_eq!(managed_review_pair_verification_count(), before);
}

#[test]
fn card_read_detects_new_loose_object_in_existing_fanout() {
    let fixture = Fixture::new();
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let repo = Repository::open_bare(lease.path()).unwrap();
    let contents = b"new loose object in an existing fanout";
    let oid = Oid::hash_object(git2::ObjectType::Blob, contents).unwrap().to_string();
    const PREFIX_BYTES: usize = 2;
    let objects = lease.path().join("objects");
    let fanout = objects.join(&oid[..PREFIX_BYTES]);
    fs::create_dir_all(&fanout).unwrap();
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    let objects_modified = fs::metadata(&objects).unwrap().modified().unwrap();
    let before = fs::metadata(&fanout).unwrap().modified().unwrap();
    let scans = managed_review_full_scan_count();
    repo.blob(contents).unwrap();
    fs::File::open(&fanout)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(before + Duration::from_secs(1)))
        .unwrap();
    fs::File::open(&objects)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(objects_modified))
        .unwrap();
    assert_eq!(fs::metadata(&objects).unwrap().modified().unwrap(), objects_modified);
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    assert_eq!(managed_review_full_scan_count(), scans + 1);
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    assert_eq!(managed_review_full_scan_count(), scans + 1);
}

#[test]
fn card_reads_never_verify_and_reject_superseded_pairs() {
    let fixture = Fixture::new();
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let before = managed_review_pair_verification_count();
    for _ in 0..2 {
        open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
        assert_eq!(managed_review_pair_verification_count(), before);
    }
    let mut next = fixture.request.clone();
    next.head = fixture.next;
    ensure(&fixture.root, &next, &ManagedReviewControl::new(), &|repo, wanted, control| {
        fixture.fetch(repo, wanted, control)
    })
    .unwrap();
    let before = managed_review_pair_verification_count();
    for _ in 0..2 {
        open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES).unwrap();
        assert_eq!(
            reason(open_managed_review_repository(
                &fixture.root,
                &fixture.request,
                MAX_SANDBOX_BYTES
            )),
            Rejection::MissingCommit
        );
        assert_eq!(managed_review_pair_verification_count(), before);
    }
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

#[test]
fn superseded_managed_read_does_not_delay_newer_card() {
    use git_engine::managed_review::with_managed_review_repository_controlled;
    use std::sync::mpsc;

    const BASE_FILES: usize = 2;
    const HANG_GUARD: Duration = Duration::from_secs(5);
    const SLOW_READ_HANG_GUARD: Duration = Duration::from_secs(15);
    let fixture = Arc::new(Fixture::with_base_files(BASE_FILES));
    let lease = ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    assert!(lease.path().is_dir());
    let slow_control = ManagedReviewControl::new();
    let worker_control = slow_control.clone();
    let worker_fixture = Arc::clone(&fixture);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let slow = std::thread::spawn(move || {
        with_managed_review_repository_controlled(
            &worker_fixture.root,
            &worker_fixture.request,
            false,
            &worker_control,
            |path| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(SLOW_READ_HANG_GUARD).unwrap();
                checked_review_file_diff(
                    path.to_str().unwrap(),
                    &worker_fixture.request.base.to_string(),
                    &worker_fixture.request.head.to_string(),
                    "file-0.txt",
                    None,
                    &|| Ok(()),
                )
            },
        )
    });
    entered_rx.recv_timeout(HANG_GUARD).unwrap();
    slow_control.cancel();
    let worker_fixture = Arc::clone(&fixture);
    let (completed_tx, completed_rx) = mpsc::channel();
    let newer = std::thread::spawn(move || {
        let opened = open_managed_review_repository(
            &worker_fixture.root,
            &worker_fixture.request,
            MAX_SANDBOX_BYTES,
        )?;
        let result = with_managed_review_repository_controlled(
            &worker_fixture.root,
            &worker_fixture.request,
            false,
            &ManagedReviewControl::new(),
            |path| {
                assert_eq!(path, opened.path());
                checked_review_file_diff(
                    path.to_str().unwrap(),
                    &worker_fixture.request.base.to_string(),
                    &worker_fixture.request.head.to_string(),
                    "file.txt",
                    None,
                    &|| Ok(()),
                )
            },
        );
        completed_tx.send(result).unwrap();
        Ok::<(), Error>(())
    });
    let completed_before_release = completed_rx.recv_timeout(HANG_GUARD);
    release_tx.send(()).unwrap();
    newer.join().unwrap().unwrap();
    assert_eq!(reason(slow.join().unwrap()), Rejection::Interrupted);
    assert!(completed_before_release.unwrap().unwrap().is_some());
}

#[test]
fn publication_tracks_current_pair_independently_for_each_pull_request() {
    let fixture = Fixture::new();
    ensure(
        &fixture.root,
        &fixture.request,
        &ManagedReviewControl::new(),
        &|repo, wanted, control| fixture.fetch(repo, wanted, control),
    )
    .unwrap();
    let mut other = fixture.request.clone();
    other.head = fixture.next;
    other.head_ref = "refs/pull/8/head".to_owned();
    ensure(&fixture.root, &other, &ManagedReviewControl::new(), &|repo, wanted, control| {
        fixture.fetch(repo, wanted, control)
    })
    .unwrap();
    let before = managed_review_pair_verification_count();
    open_managed_review_repository(&fixture.root, &fixture.request, MAX_SANDBOX_BYTES).unwrap();
    open_managed_review_repository(&fixture.root, &other, MAX_SANDBOX_BYTES).unwrap();
    assert_eq!(managed_review_pair_verification_count(), before);
}
