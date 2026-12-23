use std::cell::RefCell;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{AttributedGraph, DeviceKey, GraphOp, KeyVault, SignedChange};

const AGENT: &str = "reviewer-agent";
const PEER: u64 = 1;
const DOCUMENT: &str = "multiplan";

#[derive(Default)]
struct MemoryVault(RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

fn reason(error: Error) -> Option<TeamDocumentRejection> {
    match error {
        Error::TeamDocument { reason } => Some(reason),
        _ => None,
    }
}

#[test]
fn device_key_persists_through_the_vault() -> Result<()> {
    let vault = MemoryVault::default();
    let first = DeviceKey::load_or_create_marked(&vault)?.0;
    let second = DeviceKey::load_or_create_marked(&vault)?.0;
    assert_eq!(first.device_id(), second.device_id());
    Ok(())
}

#[test]
fn agent_change_is_attributed_and_revertible() -> Result<()> {
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;
    let mut graph = AttributedGraph::new(DOCUMENT, PEER, [key.device_id()])?;
    let change = SignedChange::sign(
        &key,
        DOCUMENT,
        Some(AGENT.to_owned()),
        vec![GraphOp::AddNode("pr1".into())],
        None,
    )?;
    graph.apply(change.clone())?;
    assert_eq!(change.attribution.device, key.device_id());
    assert_eq!(change.attribution.agent.as_deref(), Some(AGENT));
    assert_eq!(graph.document().nodes(), vec!["pr1".to_owned()]);
    graph.revert(&key, None, change.id())?;
    assert!(graph.document().nodes().is_empty());
    assert!(graph.is_reverted(change.id()));
    let again = graph.revert(&key, None, change.id()).err().and_then(reason);
    assert_eq!(again, Some(TeamDocumentRejection::AlreadyReverted));
    let second = SignedChange::sign(&key, DOCUMENT, None, Vec::new(), Some(change.id()))?;
    let replayed = graph.replay(second).err().and_then(reason);
    assert_eq!(replayed, Some(TeamDocumentRejection::DuplicateRevert));
    Ok(())
}

#[test]
fn tampered_or_untrusted_changes_are_refused() -> Result<()> {
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;
    let stranger = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;
    let mut source = AttributedGraph::new(DOCUMENT, PEER, [key.device_id()])?;
    let change =
        SignedChange::sign(&key, DOCUMENT, None, vec![GraphOp::AddNode("pr1".into())], None)?;
    source.apply(change.clone())?;
    let mut replica = AttributedGraph::new(DOCUMENT, PEER + 1, [key.device_id()])?;
    let mut tampered = change.clone();
    tampered.ops = vec![GraphOp::AddNode("pr2".into())];
    let forged = replica.apply(tampered).err().and_then(reason);
    assert_eq!(forged, Some(TeamDocumentRejection::SignatureInvalid));
    let mut outsider = AttributedGraph::new(DOCUMENT, PEER + 2, [stranger.device_id()])?;
    let untrusted = outsider.apply(change.clone()).err().and_then(reason);
    assert_eq!(untrusted, Some(TeamDocumentRejection::UntrustedDevice));
    replica.apply(change)?;
    assert_eq!(replica.document().nodes(), vec!["pr1".to_owned()]);
    Ok(())
}

#[test]
fn replay_refuses_a_second_revert_of_the_same_change() -> Result<()> {
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;
    let mut left = AttributedGraph::new(DOCUMENT, PEER, [key.device_id()])?;
    let mut right = AttributedGraph::new(DOCUMENT, PEER + 1, [key.device_id()])?;
    let change =
        SignedChange::sign(&key, DOCUMENT, None, vec![GraphOp::AddNode("pr1".into())], None)?;
    left.apply(change.clone())?;
    right.apply(change.clone())?;
    let first = left.revert(&key, None, change.id())?;
    let second = right.revert(&key, None, change.id())?;
    assert_ne!(first.id(), second.id());
    let mut stored = AttributedGraph::new(DOCUMENT, PEER + 2, [key.device_id()])?;
    stored.replay(change.clone())?;
    stored.replay(first.clone())?;
    let duplicate = stored.replay(second).err().and_then(reason);
    assert_eq!(duplicate, Some(TeamDocumentRejection::DuplicateRevert));
    assert!(stored.is_reverted(change.id()));
    assert_eq!(stored.changes().cloned().collect::<Vec<_>>(), vec![change, first]);
    Ok(())
}
