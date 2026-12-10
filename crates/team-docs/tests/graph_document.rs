use shared_errors::Result;
use team_docs::GraphDocument;

const FIRST_PEER: u64 = 1;
const SECOND_PEER: u64 = 2;

fn seeded() -> Result<GraphDocument> {
    let document = GraphDocument::new(FIRST_PEER)?;
    document.add_node("pr1")?;
    document.add_node("pr2")?;
    document.add_edge("pr1", "pr2")?;
    Ok(document)
}

#[test]
fn snapshot_round_trips() -> Result<()> {
    let document = seeded()?;
    let restored = GraphDocument::from_snapshot(SECOND_PEER, &document.snapshot()?)?;
    assert_eq!(restored.nodes(), vec!["pr1".to_owned(), "pr2".to_owned()]);
    assert_eq!(restored.edges()?, vec![("pr1".to_owned(), "pr2".to_owned())]);
    Ok(())
}

#[test]
fn concurrent_edits_converge() -> Result<()> {
    let first = seeded()?;
    let second = GraphDocument::from_snapshot(SECOND_PEER, &first.snapshot()?)?;
    first.add_node("pr3")?;
    second.add_node("pr4")?;
    first.merge(&second.all_updates()?)?;
    second.merge(&first.all_updates()?)?;
    assert_eq!(first.nodes(), second.nodes());
    assert_eq!(first.nodes().len(), 4);
    assert_eq!(first.edges()?, second.edges()?);
    Ok(())
}

#[test]
fn dangling_edge_is_repaired_on_merge() -> Result<()> {
    let first = seeded()?;
    let second = GraphDocument::from_snapshot(SECOND_PEER, &first.snapshot()?)?;
    first.remove_node("pr2")?;
    second.add_node("pr3")?;
    second.add_edge("pr2", "pr3")?;
    first.merge(&second.all_updates()?)?;
    assert!(first.edges()?.is_empty());
    second.merge(&first.all_updates()?)?;
    assert_eq!(first.nodes(), second.nodes());
    assert_eq!(first.edges()?, second.edges()?);
    Ok(())
}

#[test]
fn reloaded_replica_accepts_updates_from_behind_peer() -> Result<()> {
    let first = seeded()?;
    let second = GraphDocument::from_snapshot(SECOND_PEER, &first.snapshot()?)?;
    second.add_node("pr3")?;
    first.add_node("pr4")?;
    let reloaded = GraphDocument::from_snapshot(FIRST_PEER + SECOND_PEER, &first.snapshot()?)?;
    reloaded.merge(&second.all_updates()?)?;
    assert_eq!(reloaded.nodes().len(), 4);
    Ok(())
}

#[test]
fn edge_mutations_enforce_integrity() -> Result<()> {
    let document = seeded()?;
    assert!(document.add_edge("pr1", "pr1").is_err());
    assert!(document.add_edge("pr1", "missing").is_err());
    document.remove_node("pr2")?;
    assert!(document.edges()?.is_empty());
    Ok(())
}
