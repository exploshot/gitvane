use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::*;
use shared_types::LocalPullRequestRevisionOid;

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

impl LocalPullRequestProjectionWriter for CreateDuringListWriter {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error> {
        block_on(self.store.upsert_local_pull_request_projection(projection))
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

    fn delete(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool, Error> {
        block_on(self.store.delete_local_pull_request_projection(repository_identity, id))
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

    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.store.list_local_pull_request_projections(repository_identity))
    }

    fn delete(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool, Error> {
        block_on(self.store.delete_local_pull_request_projection(repository_identity, id))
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

fn create_request(path: String, base: String, head: String) -> CreateLocalPullRequestRequest {
    CreateLocalPullRequestRequest {
        repository_path: path,
        id: LocalPullRequestId::new(ID),
        title: TITLE.to_owned(),
        base: LocalPullRequestSource::Commit { oid: LocalCommitOid::new(base) },
        head: LocalPullRequestSource::Commit { oid: LocalCommitOid::new(head) },
    }
}

fn advance_request(
    path: String,
    revision: LocalPullRequestRevisionOid,
    head: String,
) -> AdvanceLocalPullRequestHeadRequest {
    AdvanceLocalPullRequestHeadRequest {
        repository_path: path,
        id: LocalPullRequestId::new(ID),
        expected_revision_oid: revision,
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
    )
    .unwrap();
    let LocalPullRequestCreateOutcome::Created { record, projection } = created else {
        panic!("create must commit")
    };
    assert_eq!(
        projection,
        LocalPullRequestProjection::RebuildPending {
            authoritative_revision_oid: record.revision_oid.clone(),
        }
    );
    assert!(block_on(
        store.get_local_pull_request_projection(
            record.repository_identity.clone(),
            record.id.clone()
        )
    )
    .unwrap()
    .is_none());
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
    assert!(block_on(
        store.get_local_pull_request_projection(record.repository_identity.clone(), record.id)
    )
    .unwrap()
    .is_some());
}

#[test]
fn diff_refuses_an_exact_stale_revision() {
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
fn stale_advance_refuses_without_replacing_the_projection() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (repository, store, base, head) = fixture();
    let path = repository.path().to_path_buf();
    let created = create_local_pull_request_impl(
        path.clone(),
        create_request(repository.path().to_str().unwrap().to_owned(), base, head.clone()),
        store.as_ref(),
    )
    .unwrap();
    let LocalPullRequestCreateOutcome::Created { record, .. } = created else {
        panic!("create must commit")
    };
    let stale = advance_local_pull_request_impl(
        path,
        advance_request(
            repository.path().to_str().unwrap().to_owned(),
            LocalPullRequestRevisionOid::new(STALE_REVISION_OID),
            head,
        ),
        store.as_ref(),
    )
    .unwrap();
    assert!(matches!(
        stale,
        LocalPullRequestAdvanceOutcome::Refused {
            reason: LocalPullRequestAdvanceRefusal::Changed { .. },
        }
    ));
    let stored =
        block_on(store.get_local_pull_request_projection(
            record.repository_identity.clone(),
            record.id.clone(),
        ))
        .unwrap()
        .unwrap();
    assert_eq!(stored.record, record);
}

#[test]
fn advance_projection_failure_preserves_the_new_authoritative_revision() {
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
    let repository_handle = git2::Repository::open(repository.path()).unwrap();
    let next = commit(
        &repository_handle,
        "next\n",
        Some(repository_handle.head().unwrap().target().unwrap()),
    );
    let writer = FailOnceWriter { store: Arc::clone(&store), fail: AtomicBool::new(true) };
    let advanced = advance_local_pull_request_impl(
        path.clone(),
        advance_request(
            repository.path().to_str().unwrap().to_owned(),
            record.revision_oid.clone(),
            next.to_string(),
        ),
        &writer,
    )
    .unwrap();
    let LocalPullRequestAdvanceOutcome::Advanced { record: advanced, projection } = advanced else {
        panic!("advance must commit")
    };
    assert_eq!(
        projection,
        LocalPullRequestProjection::RebuildPending {
            authoritative_revision_oid: advanced.revision_oid.clone(),
        }
    );
    let opened = open_local_pull_request_impl(
        path,
        OpenLocalPullRequestRequest {
            repository_path: repository.path().to_str().unwrap().to_owned(),
            id: advanced.id.clone(),
        },
        store.as_ref(),
    )
    .unwrap();
    assert!(
        matches!(opened, LocalPullRequestOpenOutcome::Found { record: rebuilt } if rebuilt == advanced)
    );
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
    assert!(block_on(
        store.get_local_pull_request_projection(orphan.repository_identity, orphan.id)
    )
    .unwrap()
    .is_none());
    assert!(block_on(
        store.get_local_pull_request_projection(record.repository_identity.clone(), record.id)
    )
    .unwrap()
    .is_some());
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
    assert!(block_on(store.list_local_pull_request_projections(LocalRepositoryIdentity::new(
        repository.path().to_str().unwrap(),
    )))
    .unwrap()
    .is_empty());
}
