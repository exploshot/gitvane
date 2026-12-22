use std::collections::BTreeSet;

use shared_errors::Result;
use shared_types::multiplan::{
    MultiplanCiStatus, MultiplanDependencyKind, MultiplanPrStatus, MultiplanSize,
};
use shared_types::provider::ProviderKind;
use team_docs::{
    DeviceKey, KeyVault, MultiplanDocument, PlanFacts, ProgrammeDependency, ProgrammeGroup,
    ProgrammeOutline, ProgrammePlan, ProgrammeStatement, ReadMarksDocument, ReviewStateDocument,
    ReviewThreadDocument, ReviewVerdict, StateOutcome, WEEK_MS, WeeklyRepository, WeeklyTotal,
    WeeklyTotalsDocument, week_start_ms,
};

const FIRST_PEER: u64 = 1;
const SECOND_PEER: u64 = 2;
const PROGRAMME: &str = "multiplan-one";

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
    let later = team_docs::CommentMeta { created_at: 2, ..meta() };
    first.add_comment("t1", "c1", "ann", "from first", &later)?;
    second.add_comment("t1", "c2", "bob", "from second", &meta())?;
    second.set_resolved("t1", true)?;
    exchange(&first, &second)?;
    let threads = first.threads()?;
    assert_eq!(threads, second.threads()?);
    assert_eq!(threads.len(), 1);
    let order = threads[0].comments.iter().map(|comment| comment.id.as_str());
    assert_eq!(order.collect::<Vec<_>>(), ["c2", "c1"]);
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

#[derive(Default)]
struct MemoryVault(std::cell::RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

fn device(seed: u8) -> Result<DeviceKey> {
    let vault = MemoryVault::default();
    vault.write(&[seed; 32])?;
    Ok(DeviceKey::load_or_create_marked(&vault)?.0)
}

fn programme(plans: &[(&str, i64)], edit: i64) -> ProgrammeStatement {
    let ids: Vec<String> = plans.iter().map(|(id, _)| (*id).to_owned()).collect();
    ProgrammeStatement {
        outline: ProgrammeOutline { title: "Rollout".to_owned(), goal: None },
        groups: vec![ProgrammeGroup { id: "g".to_owned(), label: "Core".to_owned(), order: 0 }],
        plans: ids
            .iter()
            .map(|id| ProgrammePlan {
                id: id.clone(),
                key: id.clone(),
                title: format!("{id} at {edit}"),
                repository: "acme/app".to_owned(),
                group: "g".to_owned(),
                steps: Vec::new(),
                size: MultiplanSize::S,
                estimated_minutes: None,
                url: None,
            })
            .collect(),
        dependencies: ids
            .windows(2)
            .map(|pair| ProgrammeDependency {
                from: pair[0].clone(),
                to: pair[1].clone(),
                kind: MultiplanDependencyKind::MergeFirst,
            })
            .collect(),
        facts: plans
            .iter()
            .map(|(id, reported_at_ms)| PlanFacts {
                plan: (*id).to_owned(),
                status: MultiplanPrStatus::InProgress,
                checks: MultiplanCiStatus::Green,
                review: None,
                mergeable: None,
                reported_at_ms: *reported_at_ms,
            })
            .collect(),
    }
}

#[test]
fn concurrent_programme_edits_converge_and_read_the_same() -> Result<()> {
    let ann = device(1)?;
    let bob = device(2)?;
    let first = MultiplanDocument::named(PROGRAMME, FIRST_PEER)?;
    let second = MultiplanDocument::named(PROGRAMME, SECOND_PEER)?;
    let members = BTreeSet::from([ann.device_id().to_hex(), bob.device_id().to_hex()]);
    assert!(first.programme(&members)?.is_none());
    let stated = first.state(&ann, Some(&programme(&[("p1", 5), ("p2", 5)], 1)))?;
    assert_eq!(stated, StateOutcome::Stated);
    let stated = second.state(&bob, Some(&programme(&[("p2", 9), ("p3", 9)], 2)))?;
    assert_eq!(stated, StateOutcome::Stated);
    exchange(&first, &second)?;
    let read = first.programme(&members)?.expect("programme");
    assert_eq!(Some(&read), second.programme(&members)?.as_ref());
    let (ann_hex, bob_hex) = (ann.device_id().to_hex(), bob.device_id().to_hex());
    let (older, newer) = if ann_hex < bob_hex { (&ann, &bob) } else { (&bob, &ann) };
    assert_eq!(read.authors, [older.device_id().to_hex(), newer.device_id().to_hex()]);
    assert_eq!(read.dependencies.len(), 2);
    let stated = first.state(&ann, Some(&programme(&[("p1", 5), ("p2", 7)], 3)))?;
    assert_eq!(stated, StateOutcome::Stated);
    exchange(&first, &second)?;
    let read = second.programme(&members)?.expect("programme");
    let drawn: Vec<_> = read
        .plans
        .iter()
        .map(|held| (held.plan.title.as_str(), held.column, held.author.as_str()))
        .collect();
    let expected = [("p1 at 3", 0, &ann_hex), ("p2 at 3", 1, &ann_hex), ("p3 at 2", 2, &bob_hex)];
    assert_eq!(drawn, expected.map(|(title, column, author)| (title, column, author.as_str())));
    let reported = |index: usize| {
        let held = read.plans[index].facts.as_ref().expect("facts");
        (held.reporter.as_str(), held.facts.reported_at_ms)
    };
    assert_eq!([reported(0), reported(2)], [(ann_hex.as_str(), 5), (bob_hex.as_str(), 9)]);
    let stated = first.state(&ann, Some(&programme(&[("p1", 8), ("p2", 8)], 3)))?;
    assert_eq!(stated, StateOutcome::Unchanged);
    assert_eq!(first.state(&ann, None)?, StateOutcome::Stated);
    exchange(&first, &second)?;
    let left = second.programme(&members)?.expect("programme");
    assert_eq!(left.authors, [bob_hex]);
    assert_eq!(left.plans.len(), 2);
    Ok(())
}

#[test]
fn snapshot_of_another_kind_is_rejected() -> Result<()> {
    let threads = ReviewThreadDocument::new(FIRST_PEER)?;
    assert!(ReadMarksDocument::from_snapshot(SECOND_PEER, &threads.snapshot()?).is_err());
    Ok(())
}

#[test]
fn pruning_removes_only_the_anchors_the_predicate_selects() -> Result<()> {
    let threads = ReviewThreadDocument::new(FIRST_PEER)?;
    let at = |head: &str| {
        let mut placed = anchor();
        placed.anchor.head_oid = head.to_owned();
        placed
    };
    threads.open_thread("t1", &at("h0"))?;
    threads.add_thread_anchor("t1", &at("h1"))?;
    threads.add_thread_anchor("t1", &at("h2"))?;
    threads.open_thread("t2", &at("h0"))?;
    let pruned = threads.prune_thread_anchors("t1", |head| Ok(head == "h0" || head == "h1"))?;
    let open = threads.threads()?;
    let heads = |id: &str| {
        open.iter()
            .find(|thread| thread.id == id)
            .map(|thread| thread.anchors.iter().map(|a| a.anchor.head_oid.clone()).collect())
            .unwrap_or_else(Vec::<String>::new)
    };
    assert_eq!(
        (pruned, heads("t1"), heads("t2")),
        (2, vec!["h2".to_owned()], vec!["h0".to_owned()])
    );
    Ok(())
}

#[test]
fn weekly_totals_add_up_per_device_and_never_shrink_until_withdrawn() -> Result<()> {
    let first = WeeklyTotalsDocument::named("weekly-totals-one", FIRST_PEER)?;
    let second = WeeklyTotalsDocument::named("weekly-totals-one", SECOND_PEER)?;
    let keys = [device(1)?, device(2)?];
    let total = |week: i64, runs: u64| WeeklyTotal {
        week_start_ms: week_start_ms(week * WEEK_MS),
        repository: None,
        agent: None,
        runs,
        finished: runs,
        completed: runs,
        duration_ms: 10,
        delivered: 1,
        merged: 1,
        edited: 1,
        edit_known: 1,
    };
    first.state(&keys[0], Some(&[total(2900, 3)]))?;
    second.state(&keys[1], Some(&[total(2900, 2)]))?;
    exchange(&first, &second)?;
    assert_eq!(first.state(&keys[0], Some(&[total(2900, 1)]))?, StateOutcome::Unchanged);
    first.state(&keys[0], Some(&[total(2901, 5)]))?;
    let members: BTreeSet<String> = keys.iter().map(|key| key.device_id().to_hex()).collect();
    let runs = |document: &WeeklyTotalsDocument| -> Result<u64> {
        Ok(document.totals(&members)?.iter().map(|stated| stated.total.runs).sum())
    };
    assert_eq!(runs(&first)?, 10);
    let overstated = WeeklyTotal { edited: 2, ..total(2901, 5) };
    assert!(first.state(&keys[0], Some(&[overstated])).is_err());
    let remote = WeeklyRepository { provider: ProviderKind::GitHub, id: "42".to_owned() };
    first.state(&keys[0], Some(&[WeeklyTotal { repository: Some(remote), ..total(2901, 5) }]))?;
    assert_eq!(runs(&first)?, 10);
    first.state(&keys[0], None)?;
    exchange(&first, &second)?;
    assert_eq!(runs(&second)?, 2);
    Ok(())
}
