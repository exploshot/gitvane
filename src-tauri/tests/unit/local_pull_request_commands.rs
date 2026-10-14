use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use shared_types::{
    LocalCommitOid, LocalPullRequestDiffRefusal, LocalPullRequestRevisionOid,
    LocalPullRequestSource,
};

const ID: &str = "fixture";
const TITLE: &str = "Fixture review";
const STALE_REVISION_OID: &str = "1111111111111111111111111111111111111111";

struct FailOnceWriter {
    store: Arc<store::SqlStore>,
    fail: AtomicBool,
}

struct CreateDuringListWriter {
    store: Arc<store::SqlStore>,
    repository_path: String,
    base: String,
    head: String,
}

struct AdvanceDuringReconcileWriter {
    store: Arc<store::SqlStore>,
    repository_path: String,
    expected_revision_oid: LocalPullRequestRevisionOid,
    next_head: String,
    advanced: AtomicBool,
}

impl LocalPullRequestProjectionWriter for CreateDuringListWriter {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error> {
        block_on(self.store.upsert_local_pull_request_projection(projection))
    }

    fn upsert_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
        expected: Option<store::LocalPullRequestProjectionRecord>,
    ) -> Result<bool, Error> {
        block_on(self.store.upsert_local_pull_request_projection_if_unchanged(projection, expected))
    }

    fn get(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.store.get_local_pull_request_projection(repository_identity, id))
    }

    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error> {
        let created = create_local_pull_request_impl(
            self.repository_path.clone().into(),
            create_request(self.repository_path.clone(), self.base.clone(), self.head.clone()),
            self.store.as_ref(),
        )?;
        assert!(matches!(created, LocalPullRequestCreateOutcome::Created { .. }));
        block_on(self.store.list_local_pull_request_projections(repository_identity))
    }

    fn delete_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
    ) -> Result<bool, Error> {
        block_on(self.store.delete_local_pull_request_projection_if_unchanged(projection))
    }
}

impl LocalPullRequestProjectionWriter for FailOnceWriter {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error> {
        if self.fail.swap(false, Ordering::SeqCst) {
            return Err(Error::Store {
                operation: "fixture_projection_write",
                table: "local_pull_request_projection".to_owned(),
                detail: "forced after authoritative ref write".to_owned(),
            });
        }
        block_on(self.store.upsert_local_pull_request_projection(projection))
    }

    fn upsert_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
        expected: Option<store::LocalPullRequestProjectionRecord>,
    ) -> Result<bool, Error> {
        block_on(self.store.upsert_local_pull_request_projection_if_unchanged(projection, expected))
    }

    fn get(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.store.get_local_pull_request_projection(repository_identity, id))
    }

    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.store.list_local_pull_request_projections(repository_identity))
    }

    fn delete_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
    ) -> Result<bool, Error> {
        block_on(self.store.delete_local_pull_request_projection_if_unchanged(projection))
    }
}

impl LocalPullRequestProjectionWriter for AdvanceDuringReconcileWriter {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error> {
        block_on(self.store.upsert_local_pull_request_projection(projection))
    }

    fn upsert_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
        expected: Option<store::LocalPullRequestProjectionRecord>,
    ) -> Result<bool, Error> {
        if !self.advanced.swap(true, Ordering::SeqCst) {
            let advanced = advance_local_pull_request_impl(
                self.repository_path.clone().into(),
                AdvanceLocalPullRequestHeadRequest {
                    repository_path: self.repository_path.clone(),
                    id: LocalPullRequestId::new(ID),
                    expected_revision_oid: self.expected_revision_oid.clone(),
                    head: LocalPullRequestSource::Commit {
                        oid: LocalCommitOid::new(self.next_head.clone()),
                    },
                },
                self.store.as_ref(),
            )?;
            assert!(matches!(advanced, LocalPullRequestAdvanceOutcome::Advanced { .. }));
        }
        block_on(self.store.upsert_local_pull_request_projection_if_unchanged(projection, expected))
    }

    fn get(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.store.get_local_pull_request_projection(repository_identity, id))
    }

    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.store.list_local_pull_request_projections(repository_identity))
    }

    fn delete_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
    ) -> Result<bool, Error> {
        block_on(self.store.delete_local_pull_request_projection_if_unchanged(projection))
    }
}

fn commit(repository: &git2::Repository, text: &str, parent: Option<git2::Oid>) -> git2::Oid {
    std::fs::write(repository.workdir().unwrap().join("file.txt"), text).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let parents = parent.map(|oid| vec![repository.find_commit(oid).unwrap()]).unwrap_or_default();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "fixture",
            &tree,
            &parents.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn fixture() -> (tempfile::TempDir, Arc<store::SqlStore>, String, String) {
    let repository_dir = tempfile::TempDir::new().unwrap();
    let repository = git2::Repository::init(repository_dir.path()).unwrap();
    let base = commit(&repository, "base\n", None);
    let head = commit(&repository, "head\n", Some(base));
    let store_dir = tempfile::TempDir::new().unwrap();
    let store = Arc::new(store::open_app_sql_store(store_dir.path()).unwrap());
    std::mem::forget(store_dir);
    (repository_dir, store, base.to_string(), head.to_string())
}

#[tokio::test]
async fn list_dispatch_uses_the_workdir_for_main_and_linked_checkouts() {
    const EXPECTED_CHECKOUTS: usize = 2;
    const EXPECTED_LOCAL_PULL_REQUESTS: usize = 1;

    let (main, store, base, head) = fixture();
    let linked_root = tempfile::tempdir().unwrap();
    let linked = linked_root.path().join("linked");
    let repository = git2::Repository::open(main.path()).unwrap();
    repository.worktree("linked", &linked, None).unwrap();
    let created = git_engine::create_local_pull_request(
        main.path().to_str().unwrap(),
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(ID).unwrap(),
            title: TITLE.to_owned(),
            base,
            head,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(matches!(created, git_engine::CreateLocalPullRequestOutcome::Created(_)));

    let identity = crate::ipc::dispatch::repository_identity_from_directory(main.path()).unwrap();
    crate::ipc::dispatch::grant_repository_to_scope(
        identity,
        main.path(),
        crate::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();

    let paths = [main.path().to_path_buf(), linked];
    assert_eq!(paths.len(), EXPECTED_CHECKOUTS);
    for path in paths {
        let writer = Arc::clone(&store);
        let outcome = run_repository_workdir_operation(
            path.to_str().unwrap().to_owned(),
            GitOperationKind::Read,
            move |workdir| list_local_pull_requests_impl(workdir, writer.as_ref()),
        )
        .await
        .unwrap();
        let LocalPullRequestListOutcome::Listed { records } = outcome else {
            panic!("list must succeed")
        };
        assert_eq!(records.len(), EXPECTED_LOCAL_PULL_REQUESTS);
        assert_eq!(
            records[0].repository_identity.as_str(),
            path.canonicalize().unwrap().to_str().unwrap()
        );
    }
}

fn create_request(path: String, base: String, head: String) -> CreateLocalPullRequestRequest {
    CreateLocalPullRequestRequest {
        repository_path: path,
        id: LocalPullRequestId::new(ID),
        title: TITLE.to_owned(),
        base: LocalPullRequestSource::Commit { oid: LocalCommitOid::new(base) },
        head: LocalPullRequestSource::Commit { oid: LocalCommitOid::new(head) },
    }
}

#[test]
fn create_projection_failure_preserves_the_ref_and_open_rebuilds_it() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, base, head) = fixture();
    let writer = FailOnceWriter { store: Arc::clone(&store), fail: AtomicBool::new(true) };
    let path = repository.path().to_path_buf();
    let created = create_local_pull_request_impl(
        path.clone(),
        create_request(repository.path().to_str().unwrap().to_owned(), base, head),
        &writer,
    );
    assert!(matches!(created, Err(Error::Store { .. })));
    let authoritative = git_engine::open_local_pull_request(
        path.to_str().unwrap(),
        &git_engine::LocalPullRequestId::parse(ID).unwrap(),
    )
    .unwrap();
    let git_engine::OpenLocalPullRequestOutcome::Found(authoritative) = authoritative else {
        panic!("authoritative pull request must remain readable")
    };
    let record = workspace_runtime::local_review_quality::record(
        repository_identity(&path).unwrap().1,
        &authoritative,
    );
    assert!(
        block_on(store.get_local_pull_request_projection(
            record.repository_identity.clone(),
            record.id.clone()
        ))
        .unwrap()
        .is_none()
    );
    let opened = open_local_pull_request_impl(
        path,
        OpenLocalPullRequestRequest {
            repository_path: repository.path().to_str().unwrap().to_owned(),
            id: record.id.clone(),
        },
        store.as_ref(),
    )
    .unwrap();
    assert!(
        matches!(opened, LocalPullRequestOpenOutcome::Found { record: ref reopened } if reopened == &record)
    );
    assert!(
        block_on(
            store.get_local_pull_request_projection(record.repository_identity.clone(), record.id)
        )
        .unwrap()
        .is_some()
    );
}

#[test]
fn diff_refuses_an_exact_stale_revision() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, base, head) = fixture();
    let path = repository.path().to_path_buf();
    let created = create_local_pull_request_impl(
        path.clone(),
        create_request(repository.path().to_str().unwrap().to_owned(), base, head),
        store.as_ref(),
    )
    .unwrap();
    let LocalPullRequestCreateOutcome::Created { record, .. } = created else {
        panic!("create must commit")
    };
    let outcome = read_local_pull_request_diff_impl(
        path,
        ReadLocalPullRequestDiffRequest {
            repository_path: repository.path().to_str().unwrap().to_owned(),
            id: record.id,
            expected_revision_oid: LocalPullRequestRevisionOid::new(STALE_REVISION_OID),
        },
    )
    .unwrap();
    assert!(matches!(
        outcome,
        ReadLocalPullRequestDiffOutcome::Refused {
            reason: LocalPullRequestDiffRefusal::Changed { .. },
        }
    ));
}

#[test]
fn list_removes_only_the_orphaned_projection_row() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, base, head) = fixture();
    let path = repository.path().to_path_buf();
    let created = create_local_pull_request_impl(
        path.clone(),
        create_request(repository.path().to_str().unwrap().to_owned(), base, head),
        store.as_ref(),
    )
    .unwrap();
    let LocalPullRequestCreateOutcome::Created { record, .. } = created else {
        panic!("create must commit")
    };
    let orphan = LocalPullRequestRecord { id: LocalPullRequestId::new("orphan"), ..record.clone() };
    block_on(store.upsert_local_pull_request_projection(store::LocalPullRequestProjectionRecord {
        record: orphan.clone(),
        projected_at: 1,
        generation: None,
    }))
    .unwrap();
    let listed = list_local_pull_requests_impl(path, store.as_ref()).unwrap();
    assert!(
        matches!(listed, LocalPullRequestListOutcome::Listed { ref records } if records == &vec![record.clone()])
    );
    assert!(
        block_on(store.get_local_pull_request_projection(orphan.repository_identity, orphan.id))
            .unwrap()
            .is_none()
    );
    assert!(
        block_on(
            store.get_local_pull_request_projection(record.repository_identity.clone(), record.id)
        )
        .unwrap()
        .is_some()
    );
}

#[test]
fn list_preserves_projection_created_between_git_and_sql_snapshots() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, base, head) = fixture();
    let path = repository.path().to_str().unwrap().to_owned();
    let writer = CreateDuringListWriter {
        store: Arc::clone(&store),
        repository_path: path.clone(),
        base,
        head,
    };

    let listed = list_local_pull_requests_impl(repository.path().to_path_buf(), &writer).unwrap();
    let LocalPullRequestListOutcome::Listed { records } = listed else {
        panic!("list must succeed")
    };
    assert_eq!(records.len(), 1);
    let projected = block_on(store.get_local_pull_request_projection(
        records[0].repository_identity.clone(),
        records[0].id.clone(),
    ))
    .unwrap();
    assert_eq!(projected.map(|value| value.record), Some(records[0].clone()));
}

#[test]
fn list_does_not_replace_an_advance_published_after_the_git_read() {
    const EXPECTED_LOCAL_PULL_REQUESTS: usize = 1;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, base, head) = fixture();
    let path = repository.path().to_str().unwrap().to_owned();
    let git_repository = git2::Repository::open(repository.path()).unwrap();
    let next_head =
        commit(&git_repository, "next head\n", Some(git2::Oid::from_str(&head).unwrap()))
            .to_string();
    let created = create_local_pull_request_impl(
        repository.path().to_path_buf(),
        create_request(path.clone(), base, head),
        store.as_ref(),
    )
    .unwrap();
    let LocalPullRequestCreateOutcome::Created { record, .. } = created else {
        panic!("create must commit")
    };
    let writer = AdvanceDuringReconcileWriter {
        store: Arc::clone(&store),
        repository_path: path.clone(),
        expected_revision_oid: record.revision_oid.clone(),
        next_head,
        advanced: AtomicBool::new(false),
    };

    let listed = list_local_pull_requests_impl(repository.path().to_path_buf(), &writer).unwrap();
    let LocalPullRequestListOutcome::Listed { records } = listed else {
        panic!("list must succeed")
    };
    assert_eq!(records.len(), EXPECTED_LOCAL_PULL_REQUESTS);
    assert_eq!(records[0], record);
    assert!(writer.advanced.load(Ordering::SeqCst));
    let projected =
        block_on(store.get_local_pull_request_projection(
            record.repository_identity.clone(),
            record.id.clone(),
        ))
        .unwrap()
        .unwrap();
    let authoritative = git_engine::open_local_pull_request(
        &path,
        &git_engine::LocalPullRequestId::parse(ID).unwrap(),
    )
    .unwrap();
    let git_engine::OpenLocalPullRequestOutcome::Found(authoritative) = authoritative else {
        panic!("advance must remain authoritative")
    };
    assert_eq!(
        projected.record,
        workspace_runtime::local_review_quality::record(record.repository_identity, &authoritative)
    );
    assert_ne!(projected.record.revision_oid, record.revision_oid);
}

#[test]
fn corrupt_authoritative_manifest_refuses_the_whole_list() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, _base, head) = fixture();
    let repository_handle = git2::Repository::open(repository.path()).unwrap();
    repository_handle
        .reference("refs/local-prs/broken", git2::Oid::from_str(&head).unwrap(), true, "fixture")
        .unwrap();
    let outcome =
        list_local_pull_requests_impl(repository.path().to_path_buf(), store.as_ref()).unwrap();
    assert!(matches!(
        outcome,
        LocalPullRequestListOutcome::Refused {
            reason: LocalPullRequestReadRefusal::Corrupt { .. },
        }
    ));
    assert!(
        block_on(store.list_local_pull_request_projections(LocalRepositoryIdentity::new(
            repository.path().to_str().unwrap(),
        )))
        .unwrap()
        .is_empty()
    );
}
