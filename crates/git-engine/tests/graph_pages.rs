use std::collections::HashMap;
use std::time::Duration;

use git2::{ObjectType, Oid, Repository};
use git_engine::{GraphPageLimits, GraphPageSession, GraphPageStore};
use shared_errors::Error;
use shared_types::{GraphPage, GraphPageRequest, GraphTruncation};
use tempfile::TempDir;

struct Fixture {
    directory: TempDir,
    repo: Repository,
    tree: Oid,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::init(directory.path()).unwrap();
        let tree = repo.treebuilder(None).unwrap().write().unwrap();
        Self { directory, repo, tree }
    }
    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }
    fn commit(&self, time: i64, parents: &[Oid], message: &str) -> Oid {
        let mut raw = format!("tree {}\n", self.tree);
        for parent in parents {
            raw.push_str(&format!("parent {parent}\n"));
        }
        raw.push_str(&format!("author Test <test@example.test> {time} +0000\ncommitter Test <test@example.test> {time} +0000\n\n{message}\n"));
        self.repo.odb().unwrap().write(ObjectType::Commit, raw.as_bytes()).unwrap()
    }
    fn tip(&self, name: &str, oid: Oid) {
        self.repo.reference(name, oid, true, "fixture").unwrap();
    }
    fn chain(&self, count: usize) -> Vec<Oid> {
        let mut commits = Vec::with_capacity(count);
        for index in 0..count {
            let parents: Vec<Oid> = commits.last().copied().into_iter().collect();
            commits.push(self.commit(index as i64, &parents, "commit"));
        }
        self.tip("refs/heads/main", *commits.last().unwrap());
        commits
    }
    fn session(&self, limits: GraphPageLimits) -> GraphPageSession {
        GraphPageSession::capture(self.path(), limits, || Ok(())).unwrap()
    }
}

fn collect_pages(
    store: &mut GraphPageStore,
    fixture: &Fixture,
    mut page: GraphPage,
    limit: u32,
) -> Vec<shared_types::CommitNode> {
    let mut nodes = Vec::new();
    loop {
        assert_eq!(page.has_more, page.next_cursor.is_some());
        nodes.extend(page.nodes);
        let Some(cursor) = page.next_cursor else { break };
        page =
            store.page(fixture.path(), &GraphPageRequest { cursor: Some(cursor), limit }).unwrap();
    }
    nodes
}

#[test]
fn pages_keep_global_retained_topology_across_clock_skew_and_ref_changes() {
    let fixture = Fixture::new();
    let root = fixture.commit(500, &[], "root");
    let left = fixture.commit(900, &[root], "left");
    let middle = fixture.commit(200, &[root], "middle");
    let right = fixture.commit(100, &[middle], "right");
    fixture.tip("refs/heads/main", left);
    fixture.tip("refs/heads/right", right);
    let limits = GraphPageLimits::default();
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let first = store.insert(fixture.session(limits.clone()), 1).unwrap();
    let new = fixture.commit(1_000, &[left], "new tip");
    fixture.tip("refs/heads/main", new);
    let nodes = collect_pages(&mut store, &fixture, first, 1);
    assert_eq!(nodes.len(), 4);
    let indices: HashMap<_, _> =
        nodes.iter().enumerate().map(|(index, node)| (node.sha.as_str(), index)).collect();
    assert!(!indices.contains_key(new.to_string().as_str()));
    let mut edges = 0;
    for (child, node) in nodes.iter().enumerate() {
        for parent in &node.parents {
            edges += 1;
            assert!(child < indices[parent.as_str()]);
        }
    }
    assert_eq!(edges, 3);
    let refreshed = store.insert(fixture.session(limits), 1).unwrap();
    assert_eq!(refreshed.nodes[0].sha, new.to_string());
}

#[test]
fn shallow_boundary_with_unavailable_parent_loads_in_initial_and_paged_graphs() {
    let fixture = Fixture::new();
    let unavailable = Oid::from_str("1111111111111111111111111111111111111111").unwrap();
    let boundary = fixture.commit(1, &[unavailable], "shallow boundary");
    let tip = fixture.commit(2, &[boundary], "tip");
    fixture.tip("refs/heads/main", tip);
    std::fs::write(fixture.repo.path().join("shallow"), format!("{boundary}\n")).unwrap();
    assert!(Repository::open(fixture.path()).unwrap().is_shallow());
    let legacy = git_engine::get_commit_graph(fixture.path()).unwrap();
    assert_eq!(legacy.len(), 2);
    let limits = GraphPageLimits::default();
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let first = store.insert(fixture.session(limits), 1).unwrap();
    let nodes = collect_pages(&mut store, &fixture, first, 1);
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[1].sha, boundary.to_string());
}

#[test]
fn cursors_reject_tampering_repository_mismatch_expiry_and_eviction() {
    let fixture = Fixture::new();
    fixture.chain(3);
    let other = Fixture::new();
    let limits = GraphPageLimits { max_sessions: 1, ..GraphPageLimits::default() };
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let cursor = store.insert(fixture.session(limits.clone()), 1).unwrap().next_cursor.unwrap();
    let request = GraphPageRequest { cursor: Some(cursor.clone()), limit: 1 };
    assert!(matches!(store.page(other.path(), &request), Err(Error::GraphCursorRejected { .. })));
    let mut tampered = cursor.clone();
    tampered.position = "0000000000000002-0000000000000000".to_string();
    assert!(matches!(
        store.page(fixture.path(), &GraphPageRequest { cursor: Some(tampered), limit: 1 }),
        Err(Error::GraphCursorRejected { .. })
    ));
    let mut malformed = cursor.clone();
    malformed.snapshot_id = "bad".to_string();
    assert!(matches!(
        store.page(fixture.path(), &GraphPageRequest { cursor: Some(malformed), limit: 1 }),
        Err(Error::GraphCursorRejected { .. })
    ));
    assert!(store
        .page(fixture.path(), &GraphPageRequest { cursor: Some(cursor), limit: 0 })
        .is_err());
    store.insert(fixture.session(limits), 1).unwrap();
    assert!(matches!(store.page(fixture.path(), &request), Err(Error::GraphCursorRejected { .. })));
    let expired_limits = GraphPageLimits { max_age: Duration::ZERO, ..GraphPageLimits::default() };
    let mut expired = GraphPageStore::new(expired_limits.clone()).unwrap();
    let cursor = expired.insert(fixture.session(expired_limits), 1).unwrap().next_cursor;
    assert!(matches!(
        expired.page(fixture.path(), &GraphPageRequest { cursor, limit: 1 }),
        Err(Error::GraphCursorRejected { .. })
    ));
}

#[test]
fn node_and_response_budgets_are_explicit_and_never_skip_a_retained_node() {
    let fixture = Fixture::new();
    fixture.chain(12);
    let limits =
        GraphPageLimits { max_nodes: 5, max_response_bytes: 1_500, ..GraphPageLimits::default() };
    let session = fixture.session(limits.clone());
    assert_eq!(session.node_count(), 5);
    let mut store = GraphPageStore::new(limits).unwrap();
    let first = store.insert(session, 5).unwrap();
    assert!(first.nodes.len() < 5);
    assert!(matches!(first.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
    let mut page = first;
    let mut population = 0;
    loop {
        assert!(serde_json::to_vec(&page).unwrap().len() <= 1_500);
        population += page.nodes.len();
        let Some(cursor) = page.next_cursor else {
            assert!(matches!(page.truncation, Some(GraphTruncation::NodeBudgetExhausted)));
            break;
        };
        page = store
            .page(fixture.path(), &GraphPageRequest { cursor: Some(cursor), limit: 5 })
            .unwrap();
    }
    assert_eq!(population, 5);
}

#[test]
fn oversized_node_reports_truncation_without_fabricating_a_commit() {
    let fixture = Fixture::new();
    let tip = fixture.commit(1, &[], &"x".repeat(2_000));
    fixture.tip("refs/heads/main", tip);
    let limits = GraphPageLimits { max_response_bytes: 1_500, ..GraphPageLimits::default() };
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let page = store.insert(fixture.session(limits), 1).unwrap();
    assert!(page.nodes.is_empty());
    assert!(!page.has_more);
    assert!(matches!(page.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
}

#[test]
fn cancellation_stops_capture_before_returning_a_session() {
    let fixture = Fixture::new();
    fixture.chain(300);
    let mut checkpoints = 0;
    let result = GraphPageSession::capture(fixture.path(), GraphPageLimits::default(), || {
        checkpoints += 1;
        if checkpoints == 3 {
            return Err(Error::JobCancelled {
                query_key: "graph".to_string(),
                sequence: 1,
                reason: "requested".to_string(),
            });
        }
        Ok(())
    });
    assert!(matches!(result, Err(Error::JobCancelled { .. })));
    assert_eq!(checkpoints, 3);
}

#[test]
fn more_than_one_hundred_thousand_commits_page_without_rewalking_the_repository() {
    const POPULATION: usize = 100_001;
    let fixture = Fixture::new();
    let expected = fixture.chain(POPULATION);
    assert_eq!(expected.len(), POPULATION);
    let limits = GraphPageLimits::default();
    let session = fixture.session(limits.clone());
    assert_eq!(session.node_count(), POPULATION);
    let mut store = GraphPageStore::new(limits).unwrap();
    let first = store.insert(session, 5_000).unwrap();
    assert!(
        first.truncation.is_none()
            || matches!(first.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted))
    );
    fixture.repo.find_reference("refs/heads/main").unwrap().delete().unwrap();
    let actual = collect_pages(&mut store, &fixture, first, 5_000);
    assert_eq!(actual.len(), POPULATION);
    for (node, expected) in actual.iter().zip(expected.iter().rev()) {
        assert_eq!(node.sha, expected.to_string());
    }
}

#[test]
fn invalid_first_page_limits_reject_before_opening_or_capturing_history() {
    for page_limit in [0, GraphPageLimits::default().max_page_nodes + 1] {
        let mut checkpoints = 0;
        let result = GraphPageSession::capture_for_page(
            "repository-must-not-be-opened",
            GraphPageLimits::default(),
            page_limit,
            || {
                checkpoints += 1;
                Ok(())
            },
        );
        assert!(matches!(result, Err(Error::Validation { .. })));
        assert_eq!(checkpoints, 0);
    }
}

#[test]
fn missing_parent_is_an_error_unless_the_commit_is_a_recorded_shallow_boundary() {
    let fixture = Fixture::new();
    let missing = Oid::from_str("1234567890123456789012345678901234567890").unwrap();
    let tip = fixture.commit(5, &[missing], "corrupt parent");
    fixture.tip("refs/heads/main", tip);
    assert_eq!(fixture.repo.references().unwrap().count(), 1);
    assert!(!fixture.repo.is_shallow());
    assert!(git_engine::get_commit_graph(fixture.path()).is_err());
    assert!(
        GraphPageSession::capture(fixture.path(), GraphPageLimits::default(), || Ok(())).is_err()
    );
}
