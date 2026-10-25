use agents::{
    CONTROL_RECORD_VERSION, LeaseId, PublicationPermit, RepositoryLeaseAcquire,
    RepositoryLeaseBackend, RepositoryLeaseControlRecord, RepositoryLeaseFence,
    RepositoryLeaseGrant, RepositoryLeaseHolder, RepositoryLeasePermit, RepositoryLeaseStatus,
};
use shared_errors::LeaseError;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct TestBackend {
    next_fence: Arc<AtomicUsize>,
    held: Arc<AtomicBool>,
    release_count: Arc<AtomicUsize>,
    record_operations: Arc<AtomicUsize>,
    publication_active: Arc<AtomicBool>,
    fenced: Arc<AtomicBool>,
    revoked: Arc<AtomicBool>,
}

struct TestOwnedPermit {
    grant: RepositoryLeaseGrant,
    held: Arc<AtomicBool>,
    release_count: Arc<AtomicUsize>,
    record_operations: Arc<AtomicUsize>,
    publication_active: Arc<AtomicBool>,
    fenced: Arc<AtomicBool>,
    revoked: Arc<AtomicBool>,
}

struct TestPublicationPermit<'permit> {
    publication_active: &'permit AtomicBool,
}

impl Drop for TestPublicationPermit<'_> {
    fn drop(&mut self) {
        self.publication_active.store(false, Ordering::SeqCst);
    }
}

impl PublicationPermit for TestPublicationPermit<'_> {
    fn checkpoint(&self) -> Result<(), LeaseError> {
        Ok(())
    }

    fn release(self) -> Result<(), LeaseError> {
        Ok(())
    }
}

impl RepositoryLeasePermit for TestOwnedPermit {
    type Publication<'permit>
        = TestPublicationPermit<'permit>
    where
        Self: 'permit;

    fn grant(&self) -> &RepositoryLeaseGrant {
        &self.grant
    }

    fn enter_publication(&self) -> Result<Self::Publication<'_>, LeaseError> {
        if self.fenced.load(Ordering::SeqCst) {
            return Err(LeaseError::RepositoryLeaseFenced {
                lease_id: self.grant.record().holder().lease_id().to_hex(),
                fence: self.grant.record().fence().get(),
            });
        }
        if self.publication_active.swap(true, Ordering::SeqCst) {
            return Err(LeaseError::RepositoryLeasePending {
                lease_id: self.grant.record().holder().lease_id().to_hex(),
                fence: self.grant.record().fence().get(),
            });
        }
        Ok(TestPublicationPermit { publication_active: self.publication_active.as_ref() })
    }

    fn release(self) -> Result<(), LeaseError> {
        if !self.revoked.load(Ordering::SeqCst) {
            self.record_operations.fetch_add(1, Ordering::SeqCst);
        }
        self.release_count.fetch_add(1, Ordering::SeqCst);
        self.held.store(false, Ordering::SeqCst);
        Ok(())
    }
}

impl RepositoryLeaseBackend for TestBackend {
    type Permit = TestOwnedPermit;

    fn try_acquire(&self, _request: RepositoryLeaseAcquire) -> Result<Self::Permit, LeaseError> {
        if self.held.swap(true, Ordering::SeqCst) {
            return Err(LeaseError::RepositoryLeaseOccupied {
                worktree: PathBuf::from("/repository/worktree"),
                owner: "agent".to_owned(),
                task_id: "task".to_owned(),
            });
        }
        let fence = u64::try_from(self.next_fence.fetch_add(1, Ordering::SeqCst))
            .map_err(|_| LeaseError::GenerationExhausted)?;
        Ok(TestOwnedPermit {
            grant: grant(fence),
            held: Arc::clone(&self.held),
            release_count: Arc::clone(&self.release_count),
            record_operations: Arc::clone(&self.record_operations),
            publication_active: Arc::clone(&self.publication_active),
            fenced: Arc::clone(&self.fenced),
            revoked: Arc::clone(&self.revoked),
        })
    }

    fn inspect(
        &self,
        _common_repository_path: &std::path::Path,
    ) -> Result<RepositoryLeaseControlRecord, LeaseError> {
        let next = self.next_fence.load(Ordering::SeqCst);
        let fence = u64::try_from(next.checked_sub(1).ok_or(LeaseError::GenerationExhausted)?)
            .map_err(|_| LeaseError::GenerationExhausted)?;
        Ok(grant(fence).record().clone())
    }

    fn break_lease(&self, grant: &RepositoryLeaseGrant) -> Result<(), LeaseError> {
        if self.publication_active.load(Ordering::SeqCst) {
            return Err(LeaseError::RepositoryLeasePending {
                lease_id: grant.record().holder().lease_id().to_hex(),
                fence: grant.record().fence().get(),
            });
        }
        self.fenced.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn assert_send<T: Send>() {}

fn assert_publication_permit_is_send<T: PublicationPermit>() {
    assert_send::<T>();
}

fn record(status: RepositoryLeaseStatus) -> RepositoryLeaseControlRecord {
    let lease_id = LeaseId::from_hex("0123456789abcdef0123456789abcdef").expect("valid lease id");
    let holder = RepositoryLeaseHolder::new(lease_id, "agent".to_owned(), "task".to_owned())
        .expect("valid holder");
    RepositoryLeaseControlRecord::new(
        holder,
        PathBuf::from("/repository/worktree"),
        RepositoryLeaseFence::new(1).expect("positive fence"),
        status,
    )
    .expect("valid record")
}

fn grant(fence: u64) -> RepositoryLeaseGrant {
    RepositoryLeaseGrant::new(
        PathBuf::from("/repository/common"),
        RepositoryLeaseControlRecord::new(
            RepositoryLeaseHolder::new(
                LeaseId::from_hex("0123456789abcdef0123456789abcdef").expect("valid lease id"),
                "agent".to_owned(),
                "task".to_owned(),
            )
            .expect("valid holder"),
            PathBuf::from("/repository/worktree"),
            RepositoryLeaseFence::new(fence).expect("positive fence"),
            RepositoryLeaseStatus::Active,
        )
        .expect("valid record"),
    )
    .expect("valid grant")
}

fn request() -> RepositoryLeaseAcquire {
    RepositoryLeaseAcquire::new(
        PathBuf::from("/repository/common"),
        PathBuf::from("/repository/worktree"),
        RepositoryLeaseHolder::new(
            LeaseId::from_hex("0123456789abcdef0123456789abcdef").expect("valid lease id"),
            "agent".to_owned(),
            "task".to_owned(),
        )
        .expect("valid holder"),
    )
    .expect("valid request")
}

fn deserialized_holder(owner: String, task_id: String) -> RepositoryLeaseHolder {
    let valid = RepositoryLeaseHolder::new(
        LeaseId::from_hex("0123456789abcdef0123456789abcdef").expect("valid lease id"),
        "agent".to_owned(),
        "task".to_owned(),
    )
    .expect("valid holder");
    let mut value = serde_json::to_value(valid).expect("serializes holder");
    value["owner"] = owner.into();
    value["task_id"] = task_id.into();
    serde_json::from_value(value).expect("deserializes holder")
}

fn backend(first_fence: usize) -> TestBackend {
    TestBackend {
        next_fence: Arc::new(AtomicUsize::new(first_fence)),
        held: Arc::new(AtomicBool::new(false)),
        release_count: Arc::new(AtomicUsize::new(0)),
        record_operations: Arc::new(AtomicUsize::new(0)),
        publication_active: Arc::new(AtomicBool::new(false)),
        fenced: Arc::new(AtomicBool::new(false)),
        revoked: Arc::new(AtomicBool::new(false)),
    }
}

#[test]
fn control_record_round_trips_all_persisted_fields() {
    let original = record(RepositoryLeaseStatus::Active);
    let decoded = RepositoryLeaseControlRecord::decode(&original.encode().expect("encodes"))
        .expect("decodes");
    assert_eq!(decoded, original);
    assert_eq!(decoded.fence().get(), 1);
    assert_eq!(decoded.holder().owner(), "agent");
    assert_eq!(decoded.holder().task_id(), "task");
    assert_eq!(decoded.status(), RepositoryLeaseStatus::Active);
}

#[test]
fn control_record_refuses_unsupported_or_malformed_input() {
    let unsupported = format!(
        concat!(
            "{{\"format_version\":{},\"holder\":{{\"lease_id\":[0,0,0,0,0,0,0,0,",
            "0,0,0,0,0,0,0,0],\"owner\":\"agent\",\"task_id\":\"task\"}},",
            "\"worktree_path\":\"/repository/worktree\",\"fence\":1,\"status\":\"active\",",
            "\"checksum\":\"0000000000000000000000000000000000000000000000000000000000000000\"}}"
        ),
        CONTROL_RECORD_VERSION + 1,
    );
    assert!(matches!(
        RepositoryLeaseControlRecord::decode(unsupported.as_bytes()),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    assert!(matches!(
        RepositoryLeaseControlRecord::decode(br#"{"format_version":1}"#),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    let encoded =
        String::from_utf8(record(RepositoryLeaseStatus::Active).encode().expect("encodes"))
            .expect("utf8 control record");
    let tampered = encoded.replacen("agent", "other", 1);
    assert!(matches!(
        RepositoryLeaseControlRecord::decode(tampered.as_bytes()),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    let nested_unknown =
        encoded.replacen("\"task_id\":\"task\"", "\"task_id\":\"task\",\"unexpected\":true", 1);
    assert_eq!(
        RepositoryLeaseControlRecord::decode(nested_unknown.as_bytes()),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { reason: "invalid json" })
    );
}

#[test]
fn control_record_refuses_unbounded_or_noncanonical_values() {
    let oversized = vec![b'x'; agents::MAX_CONTROL_RECORD_BYTES + 1];
    assert!(matches!(
        RepositoryLeaseControlRecord::decode(&oversized),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    let lease_id = LeaseId::from_hex("0123456789abcdef0123456789abcdef").expect("valid lease id");
    assert!(matches!(
        RepositoryLeaseHolder::new(lease_id, "agent\n".to_owned(), "task".to_owned()),
        Err(LeaseError::InvalidInput)
    ));
    assert!(matches!(RepositoryLeaseFence::new(0), Err(LeaseError::InvalidInput)));
}

#[test]
fn control_record_rejects_oversized_path_before_checksum_serialization() {
    const OVERSIZED_PATH_BYTES: usize = agents::MAX_CONTROL_RECORD_BYTES + 1;

    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex("0123456789abcdef0123456789abcdef").expect("valid lease id"),
        "agent".to_owned(),
        "task".to_owned(),
    )
    .expect("valid holder");
    let path = PathBuf::from(format!("/{}", "x".repeat(OVERSIZED_PATH_BYTES)));
    assert_eq!(
        RepositoryLeaseControlRecord::new(
            holder,
            path,
            RepositoryLeaseFence::new(1).expect("valid fence"),
            RepositoryLeaseStatus::Active,
        ),
        Err(LeaseError::InvalidInput)
    );
}

#[test]
fn acquire_refuses_deserialized_invalid_holder_labels() {
    const OVERSIZED_LABEL_BYTES: usize = 257;

    let control_character = deserialized_holder("agent\n".to_owned(), "task".to_owned());
    assert!(matches!(
        RepositoryLeaseAcquire::new(
            PathBuf::from("/repository/common"),
            PathBuf::from("/repository/worktree"),
            control_character,
        ),
        Err(LeaseError::InvalidInput)
    ));

    let oversized = deserialized_holder("agent".to_owned(), "x".repeat(OVERSIZED_LABEL_BYTES));
    assert!(matches!(
        RepositoryLeaseAcquire::new(
            PathBuf::from("/repository/common"),
            PathBuf::from("/repository/worktree"),
            oversized,
        ),
        Err(LeaseError::InvalidInput)
    ));
}

#[test]
fn publication_permits_are_send() {
    assert_send::<TestOwnedPermit>();
    assert_publication_permit_is_send::<TestPublicationPermit<'_>>();
}

#[test]
fn owned_permit_consumes_release_while_grant_remains_snapshot_only() {
    let backend = backend(1);
    let permit = backend.try_acquire(request()).expect("acquires owned permit");
    let snapshot = permit.grant().clone();
    assert_eq!(snapshot, permit.grant().clone());
    permit.release().expect("releases owned permit");
    assert_eq!(backend.release_count.load(Ordering::SeqCst), 1);
}

#[test]
fn publication_borrow_blocks_break_and_break_before_publication_fences() {
    let backend = backend(1);
    let permit = backend.try_acquire(request()).expect("acquires owned permit");
    let publication = permit.enter_publication().expect("enters publication");
    assert!(matches!(
        backend.break_lease(permit.grant()),
        Err(LeaseError::RepositoryLeasePending { .. })
    ));
    publication.checkpoint().expect("publication remains valid");
    drop(publication);
    backend.break_lease(permit.grant()).expect("breaks before publication");
    assert!(matches!(permit.enter_publication(), Err(LeaseError::RepositoryLeaseFenced { .. })));
    permit.release().expect("releases owned permit");
}

#[test]
fn revoked_release_closes_only_held_permit_and_successor_fence_advances() {
    let backend = backend(1);
    let permit = backend.try_acquire(request()).expect("acquires owned permit");
    let original_fence = permit.grant().record().fence().get();
    backend.revoked.store(true, Ordering::SeqCst);
    permit.release().expect("closes revoked permit");
    assert_eq!(backend.release_count.load(Ordering::SeqCst), 1);
    assert_eq!(backend.record_operations.load(Ordering::SeqCst), 0);
    let successor = backend.try_acquire(request()).expect("acquires successor");
    assert!(successor.grant().record().fence().get() > original_fence);
}
