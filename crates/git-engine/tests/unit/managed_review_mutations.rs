use super::*;

const TEST_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

struct Fixture {
    _temp: tempfile::TempDir,
    root: ManagedReviewRoot,
    directory: OwnedFd,
    path: PathBuf,
    repo: Repository,
    request: ManagedReviewRequest,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = ManagedReviewRoot::open(temp.path()).unwrap();
        let host = child_directory(&root.directory, "github.com", true).unwrap();
        let directory = child_directory(&host, "123", true).unwrap();
        let path = root.path.join("github.com/123");
        let mut request = ManagedReviewRequest {
            key: ManagedReviewKey::parse("github.com", "123").unwrap(),
            remote: ManagedReviewRemote::parse("https://github.com/owner/repo.git", "github.com")
                .unwrap(),
            base: Oid::from_str("1111111111111111111111111111111111111111").unwrap(),
            head: Oid::from_str("1111111111111111111111111111111111111111").unwrap(),
            head_ref: "refs/pull/7/head".to_owned(),
            range_commits: 0,
        };
        let repo = open_or_init(&directory, &path, &request).unwrap();
        let blob = repo.blob(b"fixture\n").unwrap();
        let mut builder = repo.treebuilder(None).unwrap();
        builder.insert("file.txt", blob, 0o100644).unwrap();
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        let oid = repo.commit(None, &signature, &signature, "fixture", &tree, &[]).unwrap();
        drop(tree);
        drop(builder);
        request.base = oid;
        request.head = oid;
        pin(&repo, &request, &ManagedReviewControl::new()).unwrap();
        usage_cache::measure(&root, &path, &directory, TEST_BUDGET_BYTES).unwrap();
        assert!(usage_cache::is_recorded(&path).unwrap());
        Self { _temp: temp, root, directory, path, repo, request }
    }
}

#[test]
fn publication_invalidates_usage_before_writing_refs() {
    let fixture = Fixture::new();
    pin(&fixture.repo, &fixture.request, &ManagedReviewControl::new()).unwrap();
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
}

#[test]
fn usage_record_survives_reopened_root_without_full_scan() {
    let Fixture { _temp, root, directory, path, .. } = Fixture::new();
    drop(root);
    let reopened = ManagedReviewRoot::open(_temp.path()).unwrap();
    assert!(usage_cache::is_recorded(&path).unwrap());
    let scans = managed_review_full_scan_count();
    usage_cache::check(&reopened, &path, &directory, TEST_BUDGET_BYTES).unwrap();
    assert_eq!(managed_review_full_scan_count() - scans, 0);
}

fn assert_release_survives_inherited_descriptor(
    acquire: fn(&OwnedFd, &ManagedReviewControl) -> Result<Lock>,
) {
    let fixture = Fixture::new();
    let lock = acquire(&fixture.root.directory, &ManagedReviewControl::new()).unwrap();
    let inherited = lock.descriptor().try_clone().unwrap();
    assert!(Lock::try_acquire(&fixture.root.directory).unwrap().is_none());
    drop(lock);
    assert!(Lock::try_acquire(&fixture.root.directory).unwrap().is_some());
    drop(inherited);
}

#[test]
fn released_exclusive_root_lock_is_free_while_a_forked_descriptor_survives() {
    assert_release_survives_inherited_descriptor(Lock::acquire);
}

#[test]
fn repository_above_its_share_is_refused_then_evicted_once_idle() {
    let fixture = Fixture::new();
    File::create(fixture.path.join("grown"))
        .unwrap()
        .set_len(storage::preparation_share(TEST_BUDGET_BYTES) + 1)
        .unwrap();
    let control = ManagedReviewControl::new().with_sandbox_quota(TEST_BUDGET_BYTES);
    for _ in 0..2 {
        assert!(matches!(
            prepare(&fixture.root, &fixture.request, &control, &|_, _, _| Ok(())),
            Err(Error::ReviewRepository {
                reason: Rejection::OverBudget { resource: Budget::DiskBytes }
            })
        ));
    }
    let other = ManagedReviewKey::parse("github.com", "456").unwrap();
    storage::reserve(&fixture.root, &other, &BTreeSet::new(), TEST_BUDGET_BYTES).unwrap();
    assert!(!fixture.path.exists());
}
