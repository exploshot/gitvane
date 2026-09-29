use super::*;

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
        usage_cache::measure(&root, &path, &directory).unwrap();
        assert!(usage_cache::is_recorded(&path).unwrap());
        Self { _temp: temp, root, host, directory, path, repo, request }
    }
}

#[test]
fn publication_invalidates_usage_before_writing_refs() {
    let fixture = Fixture::new();
    pin(&fixture.repo, &fixture.request, &ManagedReviewControl::new()).unwrap();
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
    assert_cache_retains_records_across_roots();
}

fn assert_cache_retains_records_across_roots() {
    let temp = tempfile::tempdir().unwrap();
    let mut roots = Vec::new();
    let mut first = None;
    for index in 0..MAX_SANDBOX_REPOSITORIES * 2 {
        let app = temp.path().join(format!("root-{index:03}"));
        std::fs::create_dir(&app).unwrap();
        let root = ManagedReviewRoot::open(&app).unwrap();
        let host = child_directory(&root.directory, "github.com", true).unwrap();
        let path = root.path.join("github.com/123");
        let directory = child_directory(&host, "123", true).unwrap();
        Repository::init_bare(&path).unwrap();
        usage_cache::measure(&root, &path, &directory).unwrap();
        if index == 0 {
            first = Some((path, directory));
        }
        roots.push(root);
    }
    let retained = roots
        .iter()
        .filter(|root| usage_cache::is_recorded(&root.path.join("github.com/123")).unwrap())
        .count();
    assert!(retained > MAX_SANDBOX_REPOSITORIES);
    let (path, directory) = first.unwrap();
    assert!(usage_cache::is_recorded(&path).unwrap());
    let scans = managed_review_full_scan_count();
    usage_cache::check(&roots[0], &path, &directory).unwrap();
    assert_eq!(managed_review_full_scan_count(), scans);
}

#[test]
fn analysis_publication_invalidates_non_object_usage() {
    let fixture = Fixture::new();
    let extra = fixture.path.join("analysis-data");
    File::create(extra).unwrap().set_len(MAX_REPOSITORY_BYTES + 1).unwrap();
    storage::mark_analysis(&fixture.path, &fixture.directory).unwrap();
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
    assert!(matches!(
        usage_cache::check(&fixture.root, &fixture.path, &fixture.directory),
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
    assert!(fetch(
        &fixture.repo,
        &fixture.request,
        &NoCredentials,
        &[fixture.request.head],
        &control
    )
    .is_err());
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
    assert!(install_verified_pack(
        &source.repo,
        &fixture.repo,
        &source.directory,
        &fixture.directory,
        &source.request,
        &control
    )
    .is_err());
    assert!(!usage_cache::is_recorded(&fixture.path).unwrap());
}

#[test]
fn staging_removal_invalidates_usage() {
    let fixture = Fixture::new();
    let stage_name = format!("{}{STAGING_SUFFIX}", fixture.request.key.remote_id());
    let path = fixture.path.with_file_name(&stage_name);
    let directory = child_directory(&fixture.host, &stage_name, true).unwrap();
    open_or_init(&directory, &path, &fixture.request).unwrap();
    usage_cache::measure(&fixture.root, &path, &directory).unwrap();
    assert!(usage_cache::is_recorded(&path).unwrap());
    cleanup_stage(&fixture.root, &fixture.host, fixture.request.key.host(), &stage_name).unwrap();
    assert!(!path.exists());
    assert!(!usage_cache::is_recorded(&path).unwrap());
}

#[test]
fn repository_eviction_invalidates_usage() {
    let fixture = Fixture::new();
    File::create(fixture.path.join("oversized"))
        .unwrap()
        .set_len(MAX_REPOSITORY_BYTES + 1)
        .unwrap();
    let target = ManagedReviewKey::parse("github.com", "456").unwrap();
    storage::reserve(&fixture.root, &target).unwrap();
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
