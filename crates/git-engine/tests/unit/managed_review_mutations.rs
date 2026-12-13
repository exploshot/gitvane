use super::*;

const TEST_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

struct Fixture {
    _temp: tempfile::TempDir,
    root: ManagedReviewRoot,
    host: OwnedFd,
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
        Self { _temp: temp, root, host, directory, path, repo, request }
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

#[test]
fn usage_record_survives_activity_across_64_roots() {
    let temp = tempfile::tempdir().unwrap();
    let mut roots = Vec::new();
    let mut first = None;
    const MIN_ROOTS: usize = 64;
    let root_count = MAX_SANDBOX_REPOSITORIES * 2;
    assert!(root_count >= MIN_ROOTS);
    for index in 0..root_count {
        let app = temp.path().join(format!("root-{index:03}"));
        std::fs::create_dir(&app).unwrap();
        let root = ManagedReviewRoot::open(&app).unwrap();
        let host = child_directory(&root.directory, "github.com", true).unwrap();
        let path = root.path.join("github.com/123");
        let directory = child_directory(&host, "123", true).unwrap();
        Repository::init_bare(&path).unwrap();
        usage_cache::measure(&root, &path, &directory, TEST_BUDGET_BYTES).unwrap();
        if index == 0 {
            first = Some((app, path, directory));
            drop(root);
        } else {
            roots.push(root);
        }
    }
    let (app, path, directory) = first.unwrap();
    roots.insert(0, ManagedReviewRoot::open(&app).unwrap());
    let retained = roots
        .iter()
        .filter(|root| usage_cache::is_recorded(&root.path.join("github.com/123")).unwrap())
        .count();
    assert_eq!(roots.len(), root_count);
    assert_eq!(retained, root_count);
    assert!(usage_cache::is_recorded(&path).unwrap());
    let scans = managed_review_full_scan_count();
    usage_cache::check(&roots[0], &path, &directory, TEST_BUDGET_BYTES).unwrap();
    assert_eq!(managed_review_full_scan_count(), scans);
}

#[test]
fn usage_records_evict_within_one_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = ManagedReviewRoot::open(temp.path()).unwrap();
    let host = child_directory(&root.directory, "github.com", true).unwrap();
    let record_count = usage_cache::MAX_ROOT_USAGE_RECORDS + 1;
    let mut paths = Vec::new();
    for index in 0..record_count {
        let name = format!("{index:03}");
        let path = root.path.join("github.com").join(&name);
        let directory = child_directory(&host, &name, true).unwrap();
        Repository::init_bare(&path).unwrap();
        usage_cache::measure(&root, &path, &directory, TEST_BUDGET_BYTES).unwrap();
        paths.push(path);
    }
    assert_eq!(paths.len(), record_count);
    let retained = paths.iter().filter(|path| usage_cache::is_recorded(path).unwrap()).count();
    assert_eq!(retained, usage_cache::MAX_ROOT_USAGE_RECORDS);
    assert!(!usage_cache::is_recorded(&paths[0]).unwrap());
    assert!(usage_cache::is_recorded(&paths[record_count - 1]).unwrap());
}

#[test]
fn analysis_publication_invalidates_non_object_usage() {
    let fixture = Fixture::new();
    let extra = fixture.path.join("analysis-data");
    File::create(extra).unwrap().set_len(TEST_BUDGET_BYTES + 1).unwrap();
    storage::mark_analysis(&fixture.path, &fixture.directory).unwrap();
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
    assert!(matches!(
        usage_cache::check(&fixture.root, &fixture.path, &fixture.directory, TEST_BUDGET_BYTES),
        Err(Error::ReviewRepository {
            reason: Rejection::OverBudget { resource: Budget::DiskBytes }
        })
    ));
}

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, _: &crate::CredentialRequest) -> Result<crate::GitCredential> {
        Err(refused(Rejection::CredentialUnavailable))
    }
}

#[test]
fn fetch_invalidates_usage_even_when_interrupted() {
    let fixture = Fixture::new();
    let control = ManagedReviewControl::new();
    control.cancel();
    assert!(
        fetch(&fixture.repo, &fixture.request, &NoCredentials, &[fixture.request.head], &control)
            .is_err()
    );
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
}

#[test]
fn copied_objects_invalidate_destination_usage() {
    let fixture = Fixture::new();
    let source = Fixture::new();
    let mut measured = usage(&fixture.directory).unwrap();
    copy_commit(
        &source.repo,
        &fixture.repo,
        source.request.head,
        &ManagedReviewControl::new(),
        &mut measured,
    )
    .unwrap();
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
}

#[test]
fn pack_install_invalidates_destination_usage_even_when_interrupted() {
    let fixture = Fixture::new();
    let source = Fixture::new();
    let control = ManagedReviewControl::new();
    control.cancel();
    assert!(
        install_verified_pack(
            &source.repo,
            &fixture.repo,
            &source.directory,
            &fixture.directory,
            &source.request,
            &control
        )
        .is_err()
    );
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
}

#[test]
fn staging_removal_invalidates_usage() {
    let fixture = Fixture::new();
    let stage_name = format!("{}{STAGING_SUFFIX}", fixture.request.key.remote_id());
    let path = fixture.path.with_file_name(&stage_name);
    let directory = child_directory(&fixture.host, &stage_name, true).unwrap();
    open_or_init(&directory, &path, &fixture.request).unwrap();
    usage_cache::measure(&fixture.root, &path, &directory, TEST_BUDGET_BYTES).unwrap();
    assert!(usage_cache::is_recorded(&path).unwrap());
    cleanup_stage(&fixture.root, &fixture.host, fixture.request.key.host(), &stage_name).unwrap();
    assert!(!path.exists());
    assert!(!usage_cache::is_recorded(&path).unwrap());
}

#[test]
fn repository_eviction_invalidates_usage() {
    let fixture = Fixture::new();
    File::create(fixture.path.join("oversized")).unwrap().set_len(TEST_BUDGET_BYTES + 1).unwrap();
    let target = ManagedReviewKey::parse("github.com", "456").unwrap();
    storage::reserve(&fixture.root, &target, &BTreeSet::new(), TEST_BUDGET_BYTES).unwrap();
    assert!(!fixture.path.exists());
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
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
fn released_shared_root_lock_is_free_while_a_forked_descriptor_survives() {
    assert_release_survives_inherited_descriptor(Lock::acquire_shared);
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
