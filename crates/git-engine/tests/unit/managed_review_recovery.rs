use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

const FIRST_STORAGE_ID: usize = 1000;

struct Fixture {
    temp: tempfile::TempDir,
    root: ManagedReviewRoot,
    request: ManagedReviewRequest,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = ManagedReviewRoot::open(temp.path()).unwrap();
        let request = Self::request("123");
        let path = root.path.join("github.com/123");
        Self { temp, root, request, path }
    }

    fn request(id: &str) -> ManagedReviewRequest {
        ManagedReviewRequest {
            key: ManagedReviewKey::parse("github.com", id).unwrap(),
            remote: ManagedReviewRemote::parse("https://github.com/owner/repo.git", "github.com")
                .unwrap(),
            base: Oid::from_str("1111111111111111111111111111111111111111").unwrap(),
            head: Oid::from_str("1111111111111111111111111111111111111111").unwrap(),
            head_ref: "refs/pull/7/head".to_owned(),
            range_commits: 0,
        }
    }

    fn seed(&self, id: &str, published: bool) -> ManagedReviewRequest {
        let mut request = Self::request(id);
        let host = child_directory(&self.root.directory, request.key.host(), true).unwrap();
        let directory = child_directory(&host, id, true).unwrap();
        let path = self.root.path.join(request.key.host()).join(id);
        let repo = open_or_init(&directory, &path, &request).unwrap();
        let blob = repo.blob(b"retain review data\n").unwrap();
        let mut builder = repo.treebuilder(None).unwrap();
        builder.insert("file.txt", blob, 0o100644).unwrap();
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = test_support::test_signature();
        let commit = repo.commit(None, &signature, &signature, "review", &tree, &[]).unwrap();
        request.base = commit;
        request.head = commit;
        if published {
            for name in request.pair_refs().into_iter().chain(request.current_refs()) {
                repo.reference(&name, commit, false, "published review").unwrap();
            }
        }
        request
    }

    fn prepare(
        &self,
        request: &ManagedReviewRequest,
        control: &ManagedReviewControl,
    ) -> Result<ManagedReviewLease> {
        ensure_managed_review_repository(
            &self.root,
            request,
            &crate::MissingCredentialSource,
            control,
        )
    }

    fn populate(&self) -> Vec<ManagedReviewRequest> {
        let requests: Vec<_> = (0..MAX_SANDBOX_REPOSITORIES)
            .map(|index| self.seed(&(FIRST_STORAGE_ID + index).to_string(), true))
            .collect();
        assert_eq!(
            fs::read_dir(self.root.path.join("github.com")).unwrap().count(),
            MAX_SANDBOX_REPOSITORIES
        );
        requests
    }

    fn damaged_request(&self) -> ManagedReviewRequest {
        let mut request =
            self.seed(&(FIRST_STORAGE_ID + MAX_SANDBOX_REPOSITORIES).to_string(), true);
        let repo =
            Repository::open_bare(self.root.path.join("github.com").join(request.key.remote_id()))
                .unwrap();
        let tree = repo.find_commit(request.base).unwrap().tree_id().to_string();
        fs::remove_file(repo.path().join("objects").join(&tree[..2]).join(&tree[2..])).unwrap();
        request.head = self.request.head;
        request
    }

    fn next_request(&self, current: &ManagedReviewRequest) -> ManagedReviewRequest {
        let repo = Repository::open_bare(&self.path).unwrap();
        let blob = repo.blob(b"new review data\n").unwrap();
        let mut builder = repo.treebuilder(None).unwrap();
        builder.insert("file.txt", blob, 0o100644).unwrap();
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = test_support::test_signature();
        let parent = repo.find_commit(current.head).unwrap();
        let commit = repo.commit(None, &signature, &signature, "next", &tree, &[&parent]).unwrap();
        let mut historical = current.clone();
        historical.base = commit;
        historical.head = commit;
        for name in historical.pair_refs() {
            repo.reference(&name, commit, false, "historical pair").unwrap();
        }
        let mut next = current.clone();
        next.head = commit;
        next
    }
}

fn reason<T>(result: Result<T>) -> Rejection {
    match result {
        Err(Error::ReviewRepository { reason }) => reason,
        Err(error) => panic!("wrong refusal: {error}"),
        Ok(_) => panic!("unexpected success"),
    }
}

#[test]
fn sandbox_symlink_escape_is_rejected() {
    for component in ["github.com", "github.com/123"] {
        let fixture = Fixture::new();
        let outside = tempfile::tempdir().unwrap();
        let retained = outside.path().join("retain");
        fs::write(&retained, b"user data").unwrap();
        if component.contains('/') {
            let host = fixture.root.path.join("github.com");
            fs::create_dir(&host).unwrap();
            fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let link = fixture.root.path.join(component);
        symlink(outside.path(), &link).unwrap();
        assert_eq!(
            reason(fixture.prepare(&fixture.request, &ManagedReviewControl::new())),
            Rejection::UnsafeDirectory
        );
        assert_eq!(fs::read(&retained).unwrap(), b"user data");
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
    }
}

#[test]
fn origin_mismatch_names_both_repositories_without_url_credentials() {
    let error = ManagedReviewRemote::parse(
        "https://found.fixture.invalid/team/repo.git",
        "expected.fixture.invalid",
    )
    .unwrap_err();
    assert!(matches!(
        &error,
        Error::ReviewRepository { reason: Rejection::OriginMismatch { expected, actual } }
            if expected == "expected.fixture.invalid/team/repo.git"
                && actual == "found.fixture.invalid/team/repo.git"
    ));
    let message = error.to_string();
    assert!(message.contains("expected.fixture.invalid/team/repo.git"));
    assert!(message.contains("found.fixture.invalid/team/repo.git"));
    let refused = ManagedReviewRemote::parse(
        "https://private-user:private-password@found.fixture.invalid/team/repo.git?token=private-token",
        "expected.fixture.invalid",
    ).unwrap_err().to_string();
    assert!(!refused.contains("private-user"));
    assert!(!refused.contains("private-password"));
    assert!(!refused.contains("private-token"));
}

#[test]
fn fetch_disables_hooks_submodules_redirects_and_unsafe_transports() {
    for url in [
        "file:///tmp/repo.git",
        "ssh://github.com/owner/repo.git",
        "ext::sh malicious",
        "https://secret@github.com/owner/repo.git",
        "https://github.com:port/owner/repo.git",
        "https://github.com/owner/repo.git?redirect=evil",
        "https://github.com/owner/../repo.git",
    ] {
        assert!(matches!(
            reason(ManagedReviewRemote::parse(url, "github.com")),
            Rejection::UnsafeTransport
                | Rejection::OriginMismatch { .. }
                | Rejection::InvalidLocator
        ));
    }
    for hostile in [
        "[include]\npath=/tmp/hostile\n",
        "[core]\nhooksPath=/tmp/hostile\n",
        "[fetch]\nrecurseSubmodules=true\n",
        "[http]\nfollowRedirects=true\n",
        "[protocol \"ext\"]\nallow=always\n",
    ] {
        let fixture = Fixture::new();
        let request = fixture.seed("123", true);
        let lease = fixture.prepare(&request, &ManagedReviewControl::new()).unwrap();
        assert!(Repository::open_bare(lease.path()).unwrap().is_bare());
        assert!(!lease.path().join("FETCH_HEAD").exists());
        let config = lease.path().join("config");
        let original = fs::read_to_string(&config).unwrap();
        fs::write(&config, format!("{original}{hostile}")).unwrap();
        assert_eq!(
            reason(open_managed_review_repository(&fixture.root, &request, MAX_SANDBOX_BYTES)),
            Rejection::IdentityMismatch
        );
    }
}

#[test]
fn crash_restart_does_not_accept_unpublished_objects() {
    let fixture = Fixture::new();
    let request = fixture.seed("123", false);
    assert!(Repository::open_bare(&fixture.path).unwrap().find_commit(request.head).is_ok());
    let restarted = ManagedReviewRoot::open(fixture.temp.path()).unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&restarted, &request, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
    let stage = fixture.path.with_file_name("123.staging");
    fs::create_dir(&stage).unwrap();
    fs::set_permissions(&stage, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(stage.join("incomplete-transfer"), b"partial objects").unwrap();
    let repo = Repository::open_bare(&fixture.path).unwrap();
    for name in request.pair_refs().into_iter().chain(request.current_refs()) {
        repo.reference(&name, request.head, false, "completed pair").unwrap();
    }
    let lease = ensure_managed_review_repository(
        &restarted,
        &request,
        &crate::MissingCredentialSource,
        &ManagedReviewControl::new(),
    )
    .unwrap();
    assert_eq!(lease.path(), fixture.path);
    assert!(!stage.exists());
    assert!(open_managed_review_repository(&restarted, &request, MAX_SANDBOX_BYTES).is_ok());
}

#[test]
fn symlinked_sandbox_entry_is_refused_not_followed() {
    let fixture = Fixture::new();
    fixture.seed("123", true);
    let outside = tempfile::tempdir().unwrap();
    let retained = outside.path().join("retain");
    fs::write(&retained, b"user data").unwrap();
    let link = fixture.root.path.join("github.com/1000");
    symlink(outside.path(), &link).unwrap();
    let request = Fixture::request("1001");
    assert_eq!(
        reason(fixture.prepare(&request, &ManagedReviewControl::new())),
        Rejection::UnsafeDirectory
    );
    assert_eq!(fs::read(&retained).unwrap(), b"user data");
    assert!(fs::symlink_metadata(link).unwrap().is_symlink());
}

#[test]
fn pinned_sync_over_budget_evicts_the_oldest_unpinned_repository() {
    let fixture = Fixture::new();
    let requests = fixture.populate();
    let oldest_unprotected = requests.last().unwrap();
    for (index, request) in requests.iter().enumerate() {
        let seconds = if index == 0 {
            1
        } else if request.key == oldest_unprotected.key {
            2
        } else {
            10 + index as u64
        };
        let marker = fixture
            .root
            .path
            .join("github.com")
            .join(request.key.remote_id())
            .join("gitvane-last-analysis");
        fs::File::create(marker)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    let request = fixture.damaged_request();
    fs::File::create(
        fixture
            .root
            .path
            .join("github.com")
            .join(request.key.remote_id())
            .join("gitvane-last-analysis"),
    )
    .unwrap()
    .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(100))
    .unwrap();
    let control = ManagedReviewControl::new().with_protected([requests[0].key.clone()].into());
    assert_eq!(reason(fixture.prepare(&request, &control)), Rejection::MissingCommit);
    let host = fixture.root.path.join("github.com");
    assert!(host.join(requests[0].key.remote_id()).is_dir());
    assert!(host.join(requests[1].key.remote_id()).is_dir());
    assert!(!host.join(oldest_unprotected.key.remote_id()).exists());
    assert_eq!(
        requests.iter().filter(|request| host.join(request.key.remote_id()).exists()).count(),
        requests.len() - 1
    );
    open_managed_review_repository(&fixture.root, &requests[0], MAX_SANDBOX_BYTES).unwrap();
}

#[test]
fn all_leased_repositories_refuse_budget_until_a_lease_is_released() {
    let fixture = Fixture::new();
    let requests = fixture.populate();
    let mut leases: Vec<_> = requests
        .iter()
        .map(|request| {
            open_managed_review_repository(&fixture.root, request, MAX_SANDBOX_BYTES).unwrap()
        })
        .collect();
    assert_eq!(leases.len(), fs::read_dir(fixture.root.path.join("github.com")).unwrap().count());
    let request = fixture.damaged_request();
    assert_eq!(
        reason(fixture.prepare(&request, &ManagedReviewControl::new())),
        Rejection::OverBudget { resource: Budget::RepositoryCount }
    );
    let released = leases.pop().unwrap().path().to_path_buf();
    assert_eq!(
        reason(fixture.prepare(&request, &ManagedReviewControl::new())),
        Rejection::MissingCommit
    );
    assert!(!released.exists());
    for (request, lease) in requests.iter().zip(&leases) {
        assert_eq!(
            lease.path(),
            fixture.root.path.join("github.com").join(request.key.remote_id())
        );
        open_managed_review_repository(&fixture.root, request, MAX_SANDBOX_BYTES).unwrap();
    }
}

#[test]
fn copy_path_refuses_object_over_quota() {
    let fixture = Fixture::new();
    let current = fixture.seed("123", true);
    let next = fixture.next_request(&current);
    let bytes = managed_review_repository_bytes(&fixture.root, &current.key).unwrap().unwrap();
    assert!(bytes > 0);
    let quota = bytes * (MAX_ACTIVE_PREPARATIONS as u64 + 1);
    assert_eq!(
        reason(fixture.prepare(&next, &ManagedReviewControl::new().with_sandbox_quota(quota))),
        Rejection::OverBudget { resource: Budget::DiskBytes }
    );
    open_managed_review_repository(&fixture.root, &current, MAX_SANDBOX_BYTES).unwrap();
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
}

#[test]
fn failed_new_pair_preserves_published_pair() {
    for corrupt in [false, true] {
        let fixture = Fixture::new();
        let current = fixture.seed("123", true);
        let next = fixture.next_request(&current);
        let repo = Repository::open_bare(&fixture.path).unwrap();
        let tree = repo.find_commit(next.head).unwrap().tree_id().to_string();
        let object = repo.path().join("objects").join(&tree[..2]).join(&tree[2..]);
        if corrupt {
            fs::set_permissions(&object, fs::Permissions::from_mode(0o644)).unwrap();
            fs::write(&object, b"corrupt tree").unwrap();
        } else {
            fs::remove_file(&object).unwrap();
        }
        drop(repo);
        assert!(matches!(
            reason(fixture.prepare(&next, &ManagedReviewControl::new())),
            Rejection::MissingCommit | Rejection::CorruptRepository
        ));
        open_managed_review_repository(&fixture.root, &current, MAX_SANDBOX_BYTES).unwrap();
        assert_eq!(
            reason(open_managed_review_repository(&fixture.root, &next, MAX_SANDBOX_BYTES)),
            Rejection::MissingCommit
        );
        let repo = Repository::open_bare(&fixture.path).unwrap();
        assert_eq!(repo.find_commit(current.head).unwrap().tree().unwrap().len(), 1);
    }
}

#[test]
fn no_link_fixture_analysis_succeeds_via_bare_sandbox() {
    let fixture = Fixture::new();
    let current = fixture.seed("123", true);
    let next = fixture.next_request(&current);
    let lease = fixture.prepare(&next, &ManagedReviewControl::new()).unwrap();
    let repo = Repository::open_bare(lease.path()).unwrap();
    assert!(repo.is_bare());
    assert!(repo.workdir().is_none());
    let refs: Vec<_> = repo
        .references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_owned())
        .collect();
    assert!(refs.len() >= 4);
    assert!(refs.iter().all(|name| name.starts_with("refs/gitvane/review/")));
    assert!(
        crate::checked_review_file_diff(
            lease.path().to_str().unwrap(),
            &next.base.to_string(),
            &next.head.to_string(),
            "file.txt",
            None,
            git_engine::ReviewDiffContent::Committed,
            &|| Ok(()),
        )
        .unwrap()
        .is_some()
    );
    let reused = fixture.prepare(&next, &ManagedReviewControl::new()).unwrap();
    assert_eq!(lease.path(), reused.path());
    assert!(!lease.path().join("FETCH_HEAD").exists());
    assert_eq!(
        reason(open_managed_review_repository(&fixture.root, &current, MAX_SANDBOX_BYTES)),
        Rejection::MissingCommit
    );
}
