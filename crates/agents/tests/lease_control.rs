use agents::{
    LeaseId, RepositoryLeaseControlRecord, RepositoryLeaseFence, RepositoryLeaseHolder,
    RepositoryLeaseStatus, CONTROL_RECORD_VERSION,
};
use shared_errors::LeaseError;
use std::path::PathBuf;

struct TestPublicationPermit;

impl agents::PublicationPermit for TestPublicationPermit {
    fn checkpoint(&self) -> Result<(), LeaseError> {
        Ok(())
    }
}

fn assert_send<T: Send>() {}

fn assert_publication_permit_is_send<T: agents::PublicationPermit>() {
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
fn publication_permits_are_send() {
    assert_publication_permit_is_send::<TestPublicationPermit>();
}
