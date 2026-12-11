use shared_errors::Result;
use team_docs::{
    MultiplanDocument, ReadMarksDocument, ReviewStateDocument, ReviewThreadDocument, ReviewVerdict,
};

const FIRST_PEER: u64 = 1;
const SECOND_PEER: u64 = 2;

macro_rules! replicas {
    ($document:ty) => {{
        let first = <$document>::new(FIRST_PEER)?;
        let second = <$document>::from_snapshot(SECOND_PEER, &first.snapshot()?)?;
        (first, second)
    }};
}

fn exchange<S: team_docs::Schema>(
    first: &team_docs::TeamDocument<S>,
    second: &team_docs::TeamDocument<S>,
) -> Result<()> {
    first.merge(&second.all_updates()?)?;
    second.merge(&first.all_updates()?)
}

fn anchor() -> team_docs::ThreadAnchor {
    team_docs::ThreadAnchor::kept(shared_types::ReviewAnchor {
        file_path: "src/a.rs".to_owned(),
        side: shared_types::DiffSide::New,
        line_start: 10,
        line_end: 10,
        base_oid: "b".to_owned(),
        head_oid: "h".to_owned(),
        context_hash: String::new(),
        target_hash: String::new(),
    })
}

fn meta() -> team_docs::CommentMeta {
    team_docs::CommentMeta { created_at: 1, kind: shared_types::LocalReviewAuthor::Human }
}

#[test]
fn threads_converge() -> Result<()> {
    let (first, second) = replicas!(ReviewThreadDocument);
    first.open_thread("t1", &anchor())?;
    exchange(&first, &second)?;
    first.add_comment("t1", "c1", "ann", "from first", &meta())?;
    second.add_comment("t1", "c2", "bob", "from second", &meta())?;
    second.set_resolved("t1", true)?;
    exchange(&first, &second)?;
    let threads = first.threads()?;
    assert_eq!(threads, second.threads()?);
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].comments.len(), 2);
    assert!(threads[0].resolved);
    assert!(first.add_comment("missing", "c3", "ann", "x", &meta()).is_err());
    Ok(())
}

#[test]
fn read_marks_converge_to_furthest_position() -> Result<()> {
    let (first, second) = replicas!(ReadMarksDocument);
    first.mark_read("ann", "pr1", 3)?;
    second.mark_read("ann", "pr1", 7)?;
    exchange(&first, &second)?;
    assert_eq!(first.read_position("ann", "pr1")?, Some(7));
    assert_eq!(second.read_position("ann", "pr1")?, Some(7));
    assert_eq!(first.read_position("bob", "pr1")?, None);
    Ok(())
}

#[test]
fn review_state_converges() -> Result<()> {
    let (first, second) = replicas!(ReviewStateDocument);
    first.set_verdict("ann", "h1", ReviewVerdict::Approve)?;
    second.set_verdict("ann", "h1", ReviewVerdict::RequestChanges)?;
    first.set_viewed("ann", "h1", "a.rs", true)?;
    second.set_viewed("ann", "h1", "b.rs", true)?;
    exchange(&first, &second)?;
    assert_eq!(first.verdict("ann", "h1")?, second.verdict("ann", "h1")?);
    assert_eq!(first.verdict("ann", "h1")?, Some(ReviewVerdict::RequestChanges));
    let viewed = first.viewed_files("ann", "h1")?;
    assert_eq!(viewed, second.viewed_files("ann", "h1")?);
    assert_eq!(viewed.len(), 2);
    Ok(())
}

#[test]
fn multiplans_converge() -> Result<()> {
    let (first, second) = replicas!(MultiplanDocument);
    first.set_title("m1", "Rollout")?;
    first.set_member("m1", "pr1", 1)?;
    second.set_member("m1", "pr2", 2)?;
    exchange(&first, &second)?;
    second.remove_member("m1", "pr1")?;
    first.set_member("m1", "pr3", 0)?;
    exchange(&first, &second)?;
    let members = first.members("m1")?;
    assert_eq!(members, second.members("m1")?);
    assert_eq!(members.len(), 2);
    assert_eq!(first.title("m1")?, Some("Rollout".to_owned()));
    Ok(())
}

#[test]
fn snapshot_of_another_kind_is_rejected() -> Result<()> {
    let threads = ReviewThreadDocument::new(FIRST_PEER)?;
    assert!(ReadMarksDocument::from_snapshot(SECOND_PEER, &threads.snapshot()?).is_err());
    Ok(())
}

#[test]
fn pruning_keeps_the_current_head_and_the_newest_anchors_of_the_named_thread() -> Result<()> {
    let threads = ReviewThreadDocument::new(FIRST_PEER)?;
    let placed = |head: &str, outcome: shared_types::LocalReviewAnchorOutcome| {
        let mut placed = anchor();
        placed.anchor.head_oid = head.to_owned();
        placed.outcome = outcome;
        placed
    };
    let moved = |head: &str, previous: &str| {
        placed(
            head,
            shared_types::LocalReviewAnchorOutcome::Moved {
                previous: placed(previous, shared_types::LocalReviewAnchorOutcome::Kept).anchor,
            },
        )
    };
    threads.open_thread("t1", &placed("h0", shared_types::LocalReviewAnchorOutcome::Kept))?;
    threads.add_thread_anchor("t1", &moved("h1", "h0"))?;
    threads.add_thread_anchor("t1", &moved("h2", "h1"))?;
    threads.open_thread("t2", &placed("h0", shared_types::LocalReviewAnchorOutcome::Kept))?;
    let pruned = threads.prune_thread_anchors("t1", &["h2", "h1"])?;
    let open = threads.threads()?;
    let heads = |id: &str| {
        let mut heads = open
            .iter()
            .find(|thread| thread.id == id)
            .map(|thread| thread.anchors.iter().map(|a| a.anchor.head_oid.clone()).collect())
            .unwrap_or_else(Vec::<String>::new);
        heads.sort();
        heads
    };
    assert_eq!(
        (pruned, heads("t1"), heads("t2")),
        (1, vec!["h1".to_owned(), "h2".to_owned()], vec!["h0".to_owned()])
    );
    Ok(())
}
