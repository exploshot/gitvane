#![cfg(unix)]

use providers_remote::{PendingInvalidation, invalidation_channel};
use shared_types::remote_catalog::GrantedRepository;
use shared_types::remote_events::{
    InvalidationKind, InvalidationMethod, InvalidationOrder, RepositoryInvalidation,
};
use shared_types::remote_protocol::{
    HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
    RemoteIncarnationId, RemoteSessionId, RequestId, ServerWelcome,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

const FIRST_GRANT: &str = "event-test-first-grant";
const SECOND_GRANT: &str = "event-test-second-grant";
const FRAME_BYTES: usize = 1024;

fn welcome() -> Fixture<ServerWelcome> {
    Ok(ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("event-test-nonce".to_owned())?,
        session_id: RemoteSessionId::try_from("event-test-session".to_owned())?,
        incarnation: RemoteIncarnationId::try_from("event-test-incarnation".to_owned())?,
        daemon_version: ProtocolText::try_from("event-test-daemon".to_owned())?,
        request_bytes: FRAME_BYTES,
        response_bytes: FRAME_BYTES,
    })
}

fn repository(name: &str) -> Fixture<GrantedRepository> {
    Ok(GrantedRepository {
        grant_id: RemoteGrantId::try_from(name.to_owned())?,
        label: ProtocolText::try_from(name.to_owned())?,
        repository_path: format!("/fixture/{name}"),
    })
}

fn changed(welcome: &ServerWelcome, grant: RemoteGrantId) -> Fixture<RepositoryInvalidation> {
    Ok(RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        grant_id: grant.clone(),
        epoch: RequestId::new(1)?,
        sequence: RequestId::new(1)?,
        generation: RequestId::new(1)?,
        kind: InvalidationKind::Changed,
        head_oid: None,
        updated_refs: Vec::new(),
        dirty_worktrees: vec![grant],
        timestamp: RequestId::new(1)?,
    })
}

#[test]
fn receiver_teardown_and_explicit_close_are_terminal() -> TestResult {
    let (normal, receiver) = invalidation_channel();
    drop(receiver);
    assert!(normal.closure_requested()?);
    normal.discontinue()?;
    assert!(normal.closure_requested()?);
    let (failed, mut receiver) = invalidation_channel();
    failed.discontinue()?;
    failed.close()?;
    assert!(failed.closure_requested()?);
    assert!(receiver.rearm(&welcome()?, &[]).is_err());
    Ok(())
}

#[test]
fn session_closure_wins_before_a_later_channel_failure() -> TestResult {
    let (sink, _receiver) = invalidation_channel();
    sink.close()?;
    sink.discontinue()?;
    assert!(sink.closure_requested()?);
    Ok(())
}

#[tokio::test]
async fn resync_consumes_each_grants_sequence_and_unaffected_changed_follows() -> TestResult {
    let welcome = welcome()?;
    let repositories = [repository(FIRST_GRANT)?, repository(SECOND_GRANT)?];
    let (sink, mut receiver) = invalidation_channel();
    let mut order = InvalidationOrder::default();
    for repository in &repositories {
        sink.publish(PendingInvalidation::new(
            changed(&welcome, repository.grant_id.clone())?,
            async { Ok(()) },
            || Ok(()),
        )?)?;
        let event = receiver.next().await?;
        order.accept(&event, &welcome.session_id, &welcome.incarnation)?;
        assert_eq!(event.sequence.value(), 1);
    }
    sink.discontinue()?;
    let mut advanced = changed(&welcome, repositories[0].grant_id.clone())?;
    advanced.epoch = RequestId::new(2)?;
    sink.publish(PendingInvalidation::new(advanced, async { Ok(()) }, || Ok(()))?)?;
    let resyncs = receiver.rearm(&welcome, &repositories)?;
    assert_eq!(resyncs.len(), repositories.len());
    for event in &resyncs {
        order.accept(event, &welcome.session_id, &welcome.incarnation)?;
        assert_eq!(event.kind, InvalidationKind::ResyncRequired);
        assert_eq!(event.sequence.value(), 2);
    }
    assert_eq!(resyncs[0].epoch.value(), 2);
    assert_eq!(resyncs[1].epoch.value(), 1);
    sink.publish(PendingInvalidation::new(
        changed(&welcome, repositories[1].grant_id.clone())?,
        async { Ok(()) },
        || Ok(()),
    )?)?;
    let unaffected = receiver.next().await?;
    order.accept(&unaffected, &welcome.session_id, &welcome.incarnation)?;
    assert_eq!(unaffected.grant_id, repositories[1].grant_id);
    assert_eq!(unaffected.kind, InvalidationKind::Changed);
    assert_eq!(unaffected.sequence.value(), 3);
    Ok(())
}
