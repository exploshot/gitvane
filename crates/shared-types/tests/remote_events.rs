use shared_types::remote_events::*;
use shared_types::remote_protocol::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;
fn event() -> Result<RepositoryInvalidation, shared_errors::Error> {
    let grant = RemoteGrantId::try_from("fixture-grant-one".to_owned())?;
    Ok(RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: RemoteSessionId::try_from("fixture-session-one".to_owned())?,
        incarnation: RemoteIncarnationId::try_from("fixture-daemon-one".to_owned())?,
        grant_id: grant.clone(),
        epoch: RequestId::new(1)?,
        sequence: RequestId::new(1)?,
        generation: RequestId::new(1)?,
        kind: InvalidationKind::Changed,
        head_oid: Some("a".repeat(40)),
        updated_refs: vec!["refs/heads/main".to_owned()],
        dirty_worktrees: vec![grant],
        timestamp: RequestId::new(1)?,
    })
}
#[test]
fn counters_are_strings_and_unknown_fields_are_rejected() -> TestResult {
    let event = event()?;
    let mut value = serde_json::to_value(&event)?;
    assert_eq!(value["sequence"], "1");
    assert_eq!(value["epoch"], "1");
    value["sequence"] = serde_json::json!(1);
    assert!(serde_json::from_value::<RepositoryInvalidation>(value).is_err());
    let mut value = serde_json::to_value(event)?;
    value["path"] = serde_json::json!("/private/path");
    assert!(serde_json::from_value::<RepositoryInvalidation>(value).is_err());
    Ok(())
}
#[test]
fn ordered_events_reject_replay_gaps_and_foreign_grants() -> TestResult {
    let mut event = event()?;
    let mut order = InvalidationOrder::default();
    order.accept(&event, &event.session_id, &event.incarnation)?;
    assert!(order.accept(&event, &event.session_id, &event.incarnation).is_err());
    event.sequence = RequestId::new(3)?;
    assert!(order.accept(&event, &event.session_id, &event.incarnation).is_err());
    event.kind = InvalidationKind::ResyncRequired;
    order.accept(&event, &event.session_id, &event.incarnation)?;
    event.epoch = RequestId::new(2)?;
    event.sequence = RequestId::new(1)?;
    order.accept(&event, &event.session_id, &event.incarnation)?;
    event.dirty_worktrees.push(RemoteGrantId::try_from("another-grant-id".to_owned())?);
    assert!(event.validate().is_err());
    Ok(())
}

#[test]
fn resync_after_epoch_advance_accepts_consumed_producer_sequence() -> TestResult {
    let mut event = event()?;
    let mut order = InvalidationOrder::default();
    order.accept(&event, &event.session_id, &event.incarnation)?;
    event.epoch = RequestId::new(2)?;
    event.sequence = RequestId::new(2)?;
    assert!(order.accept(&event, &event.session_id, &event.incarnation).is_err());
    event.kind = InvalidationKind::ResyncRequired;
    order.accept(&event, &event.session_id, &event.incarnation)?;
    event.kind = InvalidationKind::Changed;
    event.sequence = RequestId::new(3)?;
    order.accept(&event, &event.session_id, &event.incarnation)?;
    Ok(())
}
#[test]
fn ref_count_bytes_and_head_format_are_bounded() -> TestResult {
    let mut event = event()?;
    event.updated_refs = vec!["refs/heads/a".to_owned(); MAX_CHANGED_REFS + 1];
    assert!(event.validate().is_err());
    event.updated_refs = vec![format!("refs/heads/{}", "x".repeat(MAX_REF_BYTES))];
    assert!(event.validate().is_err());
    event.updated_refs = vec![format!("refs/heads/{}", "x".repeat(200)); MAX_CHANGED_REFS];
    assert!(event.validate().is_err());
    event.updated_refs.clear();
    event.head_oid = Some("not-a-git-oid".to_owned());
    assert!(event.validate().is_err());
    Ok(())
}
