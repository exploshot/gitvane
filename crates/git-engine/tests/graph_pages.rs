use std::process::Command;
use std::time::Duration;

use git_engine::{
    GitEnvironmentPolicy, GraphPageLimits, GraphPageSession, GraphPageStore, LogFilter,
    LogPageSelection, StockLogOptions, render_stock_log,
};
use git2::{ObjectType, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    GraphCursor, GraphPage, GraphPageRequest, GraphRefsPageRequest, GraphSeedFilter,
    GraphTruncation,
};
use tempfile::TempDir;

const UNMATCHED_AUTHOR_PATTERN: &str = r"\(";

const GRAPH_SEED_TIP_BUDGET: usize = 10_000;
const STREAMED_CURSOR_STATE_DIR: &str = "gitvane-log-cursor-state";
const GRAPH_RESPONSE_ENVELOPE_BYTES: usize = 1024;
const ALICE: &str = "Alice";
const CURSOR_INPUT_BOUND: usize = 1024 * 1024;
const MULTI_NODE_RESPONSE_BYTES: usize = 2 * GRAPH_RESPONSE_ENVELOPE_BYTES;
const INCREMENTAL_GRAPH_POPULATION: usize = 1_025;
const INCREMENTAL_GRAPH_PAGE_LIMIT: u32 = 32;
const MAX_FIRST_GRAPH_CHECKPOINTS: usize = 96;
const RANDOM_GRAPH_HISTORY_COUNT: usize = 366;
const RANDOM_GRAPH_COMMITS: usize = 12;
const RANDOM_GRAPH_FIRST_SEED: u64 = 1;
const RANDOM_GRAPH_MULTIPLIER: u64 = 6_364_136_223_846_793_005;
const RANDOM_GRAPH_INCREMENT: u64 = 1_442_695_040_888_963_407;
const RANDOM_GRAPH_MERGE_STEP: usize = 4;
const RANDOM_GRAPH_OCTOPUS_STEP: usize = 7;
const RANDOM_GRAPH_BASE_TIME: i64 = 1_700_000_000;
const RANDOM_GRAPH_DATE_OFFSET: i64 = 20;
const RANDOM_GRAPH_MERGE_PARENTS: usize = 2;
const RANDOM_GRAPH_OCTOPUS_PARENTS: usize = 3;
const RANDOM_GRAPH_EXTRA_PARENT_MODULUS: u64 = 3;
const RANDOM_GRAPH_DATE_SKEW_INTERVAL: usize = 3;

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
        self.commit_as(time, parents, message, "Test")
    }
    fn commit_as(&self, time: i64, parents: &[Oid], message: &str, author: &str) -> Oid {
        let mut raw = format!("tree {}\n", self.tree);
        for parent in parents {
            raw.push_str(&format!("parent {parent}\n"));
        }
        raw.push_str(&format!("author {author} <test@example.test> {time} +0000\ncommitter Test <test@example.test> {time} +0000\n\n{message}\n"));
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

fn next_graph_random(state: &mut u64) -> u64 {
    *state = state.wrapping_mul(RANDOM_GRAPH_MULTIPLIER).wrapping_add(RANDOM_GRAPH_INCREMENT);
    *state
}

fn test_limits() -> git_engine::GraphPageLimits {
    git_engine::GraphPageLimits {
        max_parent_walk_time: None,
        ..git_engine::GraphPageLimits::default()
    }
}

#[test]
fn random_graph_text_matches_stock_git() {
    let mut histories = 0;
    let mut merges = 0;
    let mut octopus_merges = 0;
    let mut multi_tip_histories = 0;
    let mut skewed_dates = 0;
    for seed in RANDOM_GRAPH_FIRST_SEED..RANDOM_GRAPH_FIRST_SEED + RANDOM_GRAPH_HISTORY_COUNT as u64
    {
        let fixture = Fixture::new();
        let mut state = seed;
        let mut commits = Vec::new();
        for index in 0..RANDOM_GRAPH_COMMITS {
            let mut parents = Vec::new();
            if index == RANDOM_GRAPH_MERGE_STEP {
                parents.extend([commits[index - 1], commits[0]]);
            } else if index == RANDOM_GRAPH_OCTOPUS_STEP {
                parents.extend([commits[index - 1], commits[index / 2], commits[0]]);
            } else if !commits.is_empty() {
                parents.push(commits[(next_graph_random(&mut state) as usize) % commits.len()]);
                if next_graph_random(&mut state).is_multiple_of(RANDOM_GRAPH_EXTRA_PARENT_MODULUS) {
                    let candidate =
                        commits[(next_graph_random(&mut state) as usize) % commits.len()];
                    if !parents.contains(&candidate) {
                        parents.push(candidate);
                    }
                }
            }
            merges += usize::from(parents.len() >= RANDOM_GRAPH_MERGE_PARENTS);
            octopus_merges += usize::from(parents.len() >= RANDOM_GRAPH_OCTOPUS_PARENTS);
            let time = if index.is_multiple_of(RANDOM_GRAPH_DATE_SKEW_INTERVAL) {
                skewed_dates += 1;
                RANDOM_GRAPH_BASE_TIME + index as i64 - RANDOM_GRAPH_DATE_OFFSET
            } else {
                RANDOM_GRAPH_BASE_TIME + index as i64
            };
            commits.push(fixture.commit(time, &parents, &format!("random {seed} {index}")));
        }
        let main = commits[RANDOM_GRAPH_COMMITS - 1];
        let side_parent =
            commits[(next_graph_random(&mut state) as usize) % (RANDOM_GRAPH_COMMITS - 1)];
        let side = fixture.commit(
            RANDOM_GRAPH_BASE_TIME + RANDOM_GRAPH_COMMITS as i64 - RANDOM_GRAPH_DATE_OFFSET,
            &[side_parent],
            &format!("side {seed}"),
        );
        fixture.tip("refs/heads/main", main);
        fixture.tip("refs/heads/side", side);
        let case = LogCase::tips(&[main, side], &[], None, 0);
        multi_tip_histories += 1;
        let expected_commits =
            git_log_output(&fixture, &["--format=%H", "--topo-order"], &case).lines().count();
        assert!(expected_commits > 0);
        let case = LogCase { commits: expected_commits, ..case };
        for oneline in [false, true] {
            let mut flags = vec!["--graph", "--no-decorate", "--topo-order"];
            if oneline {
                flags.push("--oneline");
            }
            let expected = git_log_output(&fixture, &flags, &case);
            let (shas, actual) =
                page_log(&fixture, &case, true, oneline, expected_commits as u32, true);
            assert_eq!(shas.len(), expected_commits);
            assert_eq!(actual, expected, "seed={seed} oneline={oneline}");
        }
        histories += 1;
    }
    assert_eq!(histories, RANDOM_GRAPH_HISTORY_COUNT);
    assert!(merges >= RANDOM_GRAPH_HISTORY_COUNT);
    assert!(octopus_merges >= RANDOM_GRAPH_HISTORY_COUNT);
    assert_eq!(multi_tip_histories, RANDOM_GRAPH_HISTORY_COUNT);
    assert!(skewed_dates >= RANDOM_GRAPH_HISTORY_COUNT);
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
        page = store
            .page(
                fixture.path(),
                &GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: None,
                    cursor: Some(cursor),
                    limit,
                },
            )
            .unwrap();
    }
    nodes
}

#[test]
fn desktop_graph_first_page_walks_only_its_boundary_and_resumes_captured_tips() {
    let fixture = Fixture::new();
    let commits = fixture.chain(INCREMENTAL_GRAPH_POPULATION);
    assert_eq!(commits.len(), INCREMENTAL_GRAPH_POPULATION);
    assert!(commits.len() > MAX_FIRST_GRAPH_CHECKPOINTS);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let mut checkpoints = 0;
    let mut page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: None,
                cursor: None,
                limit: INCREMENTAL_GRAPH_PAGE_LIMIT,
            },
            || {
                checkpoints += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(page.nodes.len(), INCREMENTAL_GRAPH_PAGE_LIMIT as usize);
    assert!(page.refs.is_empty());
    let refs_page = store
        .desktop_graph_refs_page(
            fixture.path(),
            &GraphRefsPageRequest { snapshot_id: page.snapshot_id.clone(), offset: 0 },
        )
        .unwrap();
    assert_eq!(refs_page.refs.len(), 1);
    assert_eq!(refs_page.refs[0].target_sha, commits[commits.len() - 1].to_string());
    assert!(refs_page.refs[0].is_head);
    assert!(refs_page.next_offset.is_none());
    assert!(page.has_more);
    assert!(checkpoints >= page.nodes.len());
    assert!(checkpoints <= MAX_FIRST_GRAPH_CHECKPOINTS);
    let new_tip =
        fixture.commit(INCREMENTAL_GRAPH_POPULATION as i64, &commits[commits.len() - 1..], "new");
    fixture.tip("refs/heads/main", new_tip);
    let mut actual = Vec::new();
    loop {
        assert_eq!(page.has_more, page.next_cursor.is_some());
        actual.extend(page.nodes.iter().map(|node| node.sha.clone()));
        let Some(cursor) = page.next_cursor else { break };
        page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: None,
                    cursor: Some(cursor),
                    limit: INCREMENTAL_GRAPH_PAGE_LIMIT,
                },
                || Ok(()),
            )
            .unwrap();
        assert!(page.refs.is_empty());
    }
    assert_eq!(actual.len(), commits.len());
    assert_eq!(actual, commits.iter().rev().map(Oid::to_string).collect::<Vec<_>>());
}

#[test]
fn desktop_graph_pages_follow_stock_topological_order_with_clock_skew() {
    const DAY: i64 = 24 * 60 * 60;
    let mut compared = 0;
    for skew in [1, 30 * DAY] {
        let fixture = Fixture::new();
        let root = fixture.commit(0, &[], "root");
        let newer = fixture.commit(100 * skew, &[root], "newer than its child");
        let older = fixture.commit(1, &[newer], "older");
        let side = fixture.commit(2, &[older], "side");
        let merge = fixture.commit(200 * skew, &[side, newer], "merge");
        fixture.tip("refs/heads/main", merge);
        let output = Command::new("git")
            .args(["-C", fixture.path(), "log", "--topo-order", "--format=%H", "--all"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let expected = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(expected.len(), 5);
        for indexed in [false, true] {
            if indexed {
                write_commit_graph(&fixture);
            }
            let actual = desktop_graph_shas(&fixture);
            assert_eq!(actual, expected, "skew={skew} indexed={indexed}");
            compared += 1;
        }
    }
    assert_eq!(compared, 4);
}

fn desktop_graph_shas(fixture: &Fixture) -> Vec<String> {
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let mut cursor = None;
    let mut shas = Vec::new();
    loop {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor, limit: 1 },
                || Ok(()),
            )
            .unwrap();
        shas.extend(page.nodes.into_iter().map(|node| node.sha));
        cursor = page.next_cursor;
        if cursor.is_none() {
            return shas;
        }
    }
}

#[test]
fn desktop_graph_pagination_without_commit_graph_reuses_cached_order() {
    const DIAMONDS: usize = 40;
    const PAGE_LIMIT: u32 = 10;
    let fixture = Fixture::new();
    let mut tip = fixture.commit(0, &[], "root");
    for index in 0..DIAMONDS {
        let base = 3 * index as i64;
        let left = fixture.commit(base + 1, &[tip], "left");
        let right = fixture.commit(base + 2, &[tip], "right");
        tip = fixture.commit(base + 3, &[left, right], "merge");
    }
    fixture.tip("refs/heads/main", tip);
    let output = Command::new("git")
        .args(["-C", fixture.path(), "log", "--topo-order", "--format=%H", "--all"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let expected =
        String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(expected.len(), 3 * DIAMONDS + 1);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let mut cursor = None;
    let mut shas = Vec::new();
    let mut page_index = 0;
    let mut cached_page_checkpoints = 0;
    loop {
        let mut checkpoints = 0;
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: None,
                    cursor,
                    limit: PAGE_LIMIT,
                },
                || {
                    checkpoints += 1;
                    Ok(())
                },
            )
            .unwrap();
        if page_index == 2 {
            cached_page_checkpoints = checkpoints;
        }
        shas.extend(page.nodes.into_iter().map(|node| node.sha));
        cursor = page.next_cursor;
        page_index += 1;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(shas, expected);
    assert!(page_index > 3);
    assert!(cached_page_checkpoints > 0);
    assert!(cached_page_checkpoints <= 10 * PAGE_LIMIT as usize);
}

#[test]
fn desktop_graph_order_cache_detects_unshallow_without_moving_the_tip() {
    const ORIGIN_COMMITS: usize = 5;
    let origin = Fixture::new();
    let commits = origin.chain(ORIGIN_COMMITS);
    let tip = *commits.last().unwrap();
    let clone_directory = tempfile::tempdir().unwrap();
    origin.repo.set_head("refs/heads/main").unwrap();
    let clone_status = Command::new("git")
        .args(["clone", "--quiet", "--depth", "1"])
        .arg(format!("file://{}", origin.path()))
        .arg(clone_directory.path())
        .status()
        .unwrap();
    assert!(clone_status.success());
    let clone_path = clone_directory.path().to_str().unwrap();
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let read_all_shas = |store: &mut GraphPageStore| {
        let mut cursor = None;
        let mut shas = Vec::new();
        loop {
            let page = store
                .desktop_graph_page(
                    clone_path,
                    &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor, limit: 10 },
                    || Ok(()),
                )
                .unwrap();
            shas.extend(page.nodes.into_iter().map(|node| node.sha));
            cursor = page.next_cursor;
            if cursor.is_none() {
                return shas;
            }
        }
    };
    let shallow_shas = read_all_shas(&mut store);
    assert_eq!(shallow_shas, vec![tip.to_string()]);
    let unshallow_status = Command::new("git")
        .args(["-C", clone_path, "fetch", "--quiet", "--unshallow", "origin"])
        .status()
        .unwrap();
    assert!(unshallow_status.success());
    let full_shas = read_all_shas(&mut store);
    assert_eq!(full_shas.len(), ORIGIN_COMMITS);
}

#[test]
fn desktop_graph_keeps_a_pinned_branch_in_its_first_lane() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let newer = fixture.commit(3, &[root], "newer");
    fixture.tip("refs/heads/pinned", pinned);
    fixture.tip("refs/heads/newer", newer);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let first = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(pinned.to_string()),
                cursor: None,
                limit: 1,
            },
            || Ok(()),
        )
        .unwrap();
    assert_eq!(first.nodes.len(), 1);
    assert_eq!(first.nodes[0].sha, newer.to_string());
    assert_ne!(first.layout[0].lane, 0);
    let second = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(pinned.to_string()),
                cursor: first.next_cursor,
                limit: 1,
            },
            || Ok(()),
        )
        .unwrap();
    assert_eq!(second.nodes[0].sha, pinned.to_string());
    assert_eq!(second.layout[0].lane, 0);
}

#[test]
fn desktop_graph_returns_an_empty_page_for_an_unborn_repository() {
    let fixture = Fixture::new();
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor: None, limit: 1 },
            || Ok(()),
        )
        .unwrap();
    assert!(page.nodes.is_empty());
    assert!(!page.has_more);
}

#[test]
fn log_pages_exclude_hidden_ancestry_across_multiple_positive_tips() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let old = fixture.commit(2, &[root], "old");
    let main = fixture.commit(3, &[old], "main");
    let side = fixture.commit(4, &[root], "side");
    fixture.tip("refs/heads/main", main);
    fixture.tip("refs/heads/old", old);
    fixture.tip("refs/heads/side", side);
    let filter = GraphSeedFilter { hidden_refs: vec![old.to_string()], solo_ref: None };
    let positive_refs = vec![main.to_string(), old.to_string(), side.to_string()];
    let limits = test_limits();
    let session = GraphPageSession::capture_for_log(
        fixture.path(),
        limits.clone(),
        1,
        Some(&filter),
        LogPageSelection {
            positive_refs: &positive_refs,
            filter: &LogFilter::default(),
            graph: false,
        },
        GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    let mut store = GraphPageStore::new(limits).unwrap();
    let first = store.insert(session, 1).unwrap();
    assert_eq!(first.nodes.len(), 1);
    let cursor = first.next_cursor.unwrap();
    let second = store
        .log_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: Some(filter),
                pinned_sha: None,
                cursor: Some(cursor.clone()),
                limit: 1,
            },
            &positive_refs,
            &LogFilter::default(),
            false,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert_eq!(second.nodes.len(), 1);
    assert!(!second.has_more);
    let actual: std::collections::HashSet<_> =
        [first.nodes[0].sha.as_str(), second.nodes[0].sha.as_str()].into_iter().collect();
    assert_eq!(actual.len(), 2);
    assert_eq!(actual, [main.to_string(), side.to_string()].iter().map(String::as_str).collect());
}

#[test]
fn unreadable_author_pattern_is_a_typed_git_error() {
    let fixture = Fixture::new();
    let commits = fixture.chain(2);
    assert_eq!(commits.len(), 2);
    let positive = vec![commits[1].to_string()];
    let filter =
        LogFilter { author: Some(UNMATCHED_AUTHOR_PATTERN.to_owned()), ..LogFilter::default() };
    let result = GraphPageSession::capture_for_log(
        fixture.path(),
        test_limits(),
        1,
        None,
        LogPageSelection { positive_refs: &positive, filter: &filter, graph: false },
        GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    );
    assert!(matches!(result, Err(Error::Git { operation: "filter_log", .. })));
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
    let limits = test_limits();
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
    let limits = GraphPageLimits { max_sessions: 1, ..test_limits() };
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let cursor = store.insert(fixture.session(limits.clone()), 1).unwrap().next_cursor.unwrap();
    let request = GraphPageRequest {
        pinned_sha: None,
        seed_filter: None,
        cursor: Some(cursor.clone()),
        limit: 1,
    };
    assert!(matches!(store.page(other.path(), &request), Err(Error::GraphCursorRejected { .. })));
    let mut tampered = cursor.clone();
    tampered.position = "0000000000000002-0000000000000000".to_string();
    assert!(matches!(
        store.page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: Some(tampered),
                limit: 1
            },
        ),
        Err(Error::GraphCursorRejected { .. })
    ));
    let mut malformed = cursor.clone();
    malformed.snapshot_id = "bad".to_string();
    assert!(matches!(
        store.page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: Some(malformed),
                limit: 1
            },
        ),
        Err(Error::GraphCursorRejected { .. })
    ));
    assert!(
        store
            .page(
                fixture.path(),
                &GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: None,
                    cursor: Some(cursor),
                    limit: 0
                },
            )
            .is_err()
    );
    store.insert(fixture.session(limits), 1).unwrap();
    assert!(matches!(store.page(fixture.path(), &request), Err(Error::GraphCursorRejected { .. })));
    let expired_limits = GraphPageLimits { max_age: Duration::ZERO, ..test_limits() };
    let mut expired = GraphPageStore::new(expired_limits.clone()).unwrap();
    let cursor = expired.insert(fixture.session(expired_limits), 1).unwrap().next_cursor;
    assert!(matches!(
        expired.page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor, limit: 1 },
        ),
        Err(Error::GraphCursorRejected { .. })
    ));
}

#[test]
fn node_and_response_budgets_are_explicit_and_never_skip_a_retained_node() {
    let fixture = Fixture::new();
    fixture.chain(12);
    let limits = GraphPageLimits {
        max_nodes: 5,
        max_response_bytes: MULTI_NODE_RESPONSE_BYTES,
        ..test_limits()
    };
    let session = fixture.session(limits.clone());
    let mut store = GraphPageStore::new(limits).unwrap();
    let first = store.insert(session, 5).unwrap();
    assert!(first.nodes.len() < 5);
    assert!(matches!(first.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
    let mut page = first;
    let mut population = 0;
    loop {
        assert!(serde_json::to_vec(&page).unwrap().len() <= MULTI_NODE_RESPONSE_BYTES);
        population += page.nodes.len();
        let Some(cursor) = page.next_cursor else {
            assert!(matches!(page.truncation, Some(GraphTruncation::NodeBudgetExhausted)));
            break;
        };
        page = store
            .page(
                fixture.path(),
                &GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: None,
                    cursor: Some(cursor),
                    limit: 5,
                },
            )
            .unwrap();
    }
    assert_eq!(population, 5);
}

struct LogCase {
    positive: Vec<String>,
    hidden: Vec<String>,
    filter: LogFilter,
    commits: usize,
}

impl LogCase {
    fn new(positive: Oid, hidden: &[Oid], author: Option<&str>, commits: usize) -> Self {
        Self::tips(&[positive], hidden, author, commits)
    }

    fn tips(positive: &[Oid], hidden: &[Oid], author: Option<&str>, commits: usize) -> Self {
        Self {
            positive: positive.iter().map(Oid::to_string).collect(),
            hidden: hidden.iter().map(Oid::to_string).collect(),
            filter: LogFilter { author: author.map(str::to_owned), ..LogFilter::default() },
            commits,
        }
    }

    fn selection(&self) -> Vec<String> {
        let mut args: Vec<String> =
            self.filter.author.iter().map(|author| format!("--author={author}")).collect();
        args.extend(self.filter.since.iter().map(|since| format!("--since={since}")));
        args.extend(self.filter.until.iter().map(|until| format!("--until={until}")));
        args.extend(self.positive.iter().cloned());
        args.extend(self.hidden.iter().map(|hidden| format!("^{hidden}")));
        if !self.filter.paths.is_empty() {
            args.push("--".to_owned());
            args.extend(self.filter.paths.iter().cloned());
        }
        args
    }

    fn seed_filter(&self) -> Option<GraphSeedFilter> {
        (!self.hidden.is_empty())
            .then(|| GraphSeedFilter { hidden_refs: self.hidden.clone(), solo_ref: None })
    }
}

fn git_log_output(fixture: &Fixture, flags: &[&str], case: &LogCase) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(fixture.path())
        .arg("log")
        .args(flags)
        .args(case.selection())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn page_log(
    fixture: &Fixture,
    case: &LogCase,
    graph: bool,
    oneline: bool,
    limit: u32,
    portable: bool,
) -> (Vec<String>, String) {
    let limits = test_limits();
    let mut store = if portable {
        GraphPageStore::new_portable(limits.clone()).unwrap()
    } else {
        GraphPageStore::new(limits.clone()).unwrap()
    };
    let mut cursor = None;
    let mut shas = Vec::new();
    let mut text = String::new();
    let mut pages = 0;
    loop {
        let request = GraphPageRequest {
            pinned_sha: None,
            seed_filter: case.seed_filter(),
            cursor: cursor.clone(),
            limit,
        };
        let page = if portable {
            store
                .streamed_log_page_with_cursor_budget(
                    fixture.path(),
                    &request,
                    LogPageSelection { positive_refs: &case.positive, filter: &case.filter, graph },
                    git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
                    GitEnvironmentPolicy::ScrubInherited,
                    || Ok(()),
                )
                .unwrap()
        } else if cursor.is_none() {
            let session = GraphPageSession::capture_for_log(
                fixture.path(),
                limits.clone(),
                limit,
                request.seed_filter.as_ref(),
                LogPageSelection { positive_refs: &case.positive, filter: &case.filter, graph },
                GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
            store.insert(session, limit).unwrap()
        } else {
            store
                .log_page(
                    fixture.path(),
                    &request,
                    &case.positive,
                    &case.filter,
                    graph,
                    GitEnvironmentPolicy::ScrubInherited,
                )
                .unwrap()
        };
        assert!(!page.nodes.is_empty());
        assert!(page.nodes.len() <= limit as usize);
        assert_eq!(page.has_more, page.next_cursor.is_some());
        if graph || oneline {
            let commits = page.nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>();
            let anchored = case.positive.len() == 1
                && case.hidden.is_empty()
                && case.filter == LogFilter::default()
                && page.opening_rails.len() <= 1;
            let render_refs = if anchored {
                std::slice::from_ref(&page.nodes[0].sha)
            } else {
                case.positive.as_slice()
            };
            let rendered = if graph && portable {
                git_engine::render_graph_page_with_input_state(
                    fixture.path(),
                    git_engine::capture_graph_render_state(fixture.path(), cursor.as_ref())
                        .unwrap()
                        .as_ref(),
                    &page,
                    oneline,
                    &case.hidden,
                    &case.filter,
                    test_limits().parent_walk_options(GitEnvironmentPolicy::ScrubInherited),
                )
                .unwrap()
            } else {
                git_engine::render_stock_log(
                    fixture.path(),
                    StockLogOptions {
                        graph,
                        oneline,
                        skip: if anchored { 0 } else { page.layout[0].row },
                        commits: &commits,
                    },
                    render_refs,
                    &case.hidden,
                    &case.filter,
                    GitEnvironmentPolicy::ScrubInherited,
                    || Ok(()),
                )
                .unwrap()
            };
            text.push_str(&rendered);
        }
        shas.extend(page.nodes.iter().map(|node| node.sha.clone()));
        pages += 1;
        assert!(pages <= case.commits);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    (shas, text)
}

fn assert_paged_log_matches_unpaged(fixture: &Fixture, case: &LogCase) {
    assert!(case.commits > 0);
    let mut compared = 0;
    for graph in [false, true] {
        let order = if graph { vec!["--format=%H", "--topo-order"] } else { vec!["--format=%H"] };
        let expected_shas: Vec<String> =
            git_log_output(fixture, &order, case).lines().map(str::to_owned).collect();
        assert_eq!(expected_shas.len(), case.commits);
        for oneline in [false, true] {
            let mut flags = vec!["--no-decorate"];
            if graph {
                flags.push("--graph");
            }
            if oneline {
                flags.push("--oneline");
            }
            let expected_text = if graph || oneline {
                git_log_output(fixture, &flags, case)
            } else {
                String::new()
            };
            assert_eq!(expected_text.is_empty(), !(graph || oneline));
            for limit in 1..=3 {
                for portable in [true, false] {
                    let (shas, text) = page_log(fixture, case, graph, oneline, limit, portable);
                    assert_eq!(
                        shas, expected_shas,
                        "graph={graph} oneline={oneline} limit={limit} portable={portable}"
                    );
                    assert_eq!(
                        text, expected_text,
                        "graph={graph} oneline={oneline} limit={limit} portable={portable}"
                    );
                    compared += 1;
                }
            }
        }
    }
    assert_eq!(compared, 24);
}

#[test]
fn paged_log_of_interleaved_octopus_history_equals_the_unpaged_log() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(1, &[], "base", "Alice");
    let a1 = fixture.commit_as(2, &[base], "a1\n\nfirst body line\nsecond body line", "Alice");
    let b1 = fixture.commit_as(3, &[base], "b1", "Bob");
    let a2 = fixture.commit_as(4, &[a1], "a2", "Alice");
    let b2 = fixture.commit_as(5, &[b1], "b2", "Bob");
    let matched_merge = fixture.commit_as(6, &[a2, b2], "matched merge", "Alice");
    let c1 = fixture.commit_as(7, &[base], "c1", "Bob");
    let d1 = fixture.commit_as(7, &[base], "d1", "Alice");
    let octopus = fixture.commit_as(8, &[matched_merge, c1, d1], "octopus", "Bob");
    let pre = fixture.commit_as(9, &[octopus], "pre", "Alice");
    let tip = fixture.commit_as(10, &[pre], &format!("tip\n\n* commit {pre}\nbody"), "Alice");
    fixture.tip("refs/heads/main", tip);
    for indexed in [false, true] {
        if indexed {
            write_commit_graph(&fixture);
        }
        assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[], Some("Alice"), 7));
        assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[], None, 11));
        assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[b1], Some("Alice"), 6));
        assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[b1], None, 9));
    }
}

#[test]
fn log_of_a_linked_worktree_ends_at_the_shallow_boundary() {
    let main = Fixture::new();
    let commits = main.chain(5);
    main.repo.set_head("refs/heads/main").unwrap();
    let cut = commits[0].to_string();
    std::fs::remove_file(main.repo.path().join("objects").join(&cut[..2]).join(&cut[2..])).unwrap();
    std::fs::write(main.repo.path().join("shallow"), format!("{}\n", commits[1])).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let status = Command::new("git")
        .args(["-C", main.path(), "worktree", "add", "-q", "--detach"])
        .arg(directory.path())
        .status()
        .unwrap();
    assert!(status.success());
    let repo = Repository::open(directory.path()).unwrap();
    let linked = Fixture { directory, repo, tree: main.tree };
    assert_paged_log_matches_unpaged(&linked, &LogCase::new(commits[4], &[], None, 4));
}

fn write_commit_graph(fixture: &Fixture) {
    let status = Command::new("git")
        .args(["-C", fixture.path(), "commit-graph", "write", "--reachable"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(fixture.repo.path().join("objects/info/commit-graph").exists());
}

fn tree_of(repo: &Repository, files: &[(&str, &str)]) -> Oid {
    const FILE: i32 = 0o100_644;
    const DIRECTORY: i32 = 0o040_000;
    let mut root = repo.treebuilder(None).unwrap();
    let mut nested = repo.treebuilder(None).unwrap();
    for (path, content) in files {
        let blob = repo.blob(content.as_bytes()).unwrap();
        match path.strip_prefix("dir/") {
            Some(name) => nested.insert(name, blob, FILE).unwrap(),
            None => root.insert(path, blob, FILE).unwrap(),
        };
    }
    root.insert("dir", nested.write().unwrap(), DIRECTORY).unwrap();
    root.write().unwrap()
}

fn assert_log_and_text_match_stock_git(fixture: &Fixture, case: &LogCase) -> usize {
    let limits = test_limits();
    let mut matched = 0;
    for graph in [false, true] {
        let order = if graph { vec!["--format=%H", "--topo-order"] } else { vec!["--format=%H"] };
        let expected: Vec<String> =
            git_log_output(fixture, &order, case).lines().map(str::to_owned).collect();
        let session = GraphPageSession::capture_for_log(
            fixture.path(),
            limits.clone(),
            limits.max_page_nodes,
            case.seed_filter().as_ref(),
            LogPageSelection { positive_refs: &case.positive, filter: &case.filter, graph },
            GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
        let mut store = GraphPageStore::new(limits.clone()).unwrap();
        let page = store.insert(session, limits.max_page_nodes).unwrap();
        assert_eq!(page_shas(&page), expected, "graph={graph} {:?}", case.selection());
        for oneline in [true, false] {
            if !(graph || oneline) {
                continue;
            }
            let mut flags = vec!["--no-decorate"];
            flags.extend(graph.then_some("--graph"));
            flags.extend(oneline.then_some("--oneline"));
            let text = render_stock_log(
                fixture.path(),
                StockLogOptions { graph, oneline, skip: 0, commits: &expected },
                &case.positive,
                &case.hidden,
                &case.filter,
                GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
            let stock = git_log_output(fixture, &flags, case);
            assert_eq!(text, stock, "{flags:?} {:?}", case.selection());
        }
        matched += expected.len();
    }
    matched
}

#[test]
fn filtered_log_and_its_text_match_stock_git() {
    let mut fixture = Fixture::new();
    let files = |fixture: &Fixture, a: &str, b: &str, other: &str| {
        tree_of(&fixture.repo, &[("a", a), ("dir/b", b), ("other", other)])
    };
    fixture.tree = files(&fixture, "1", "1", "1");
    let base = fixture.commit_as(1, &[], "base", "Alice");
    fixture.tree = files(&fixture, "2", "1", "1");
    let left = fixture.commit_as(2, &[base], "left\n\nbody\twith tab  \n\n\n  last\n", "Alice");
    fixture.tree = files(&fixture, "2", "1", "2");
    let left_tip = fixture.commit_as(3, &[left], "two\nsubject lines", "Bob");
    fixture.tree = files(&fixture, "1", "2", "1");
    let right = fixture.commit_as(4, &[base], "right", "Carol (ops)");
    fixture.tree = files(&fixture, "2", "2", "2");
    let merge = fixture.commit_as(5, &[left_tip, right], "merge", "Bob");
    fixture.tree = files(&fixture, "3", "2", "2");
    let after = fixture.commit_as(6, &[merge], "after", "Alice");
    fixture.tree = files(&fixture, "3", "2", "3");
    let tip = fixture.commit_as(7, &[after], "tip", "Carol (ops)");
    fixture.tip("refs/heads/main", tip);
    std::fs::write(
        fixture.directory.path().join(".mailmap"),
        "Alice Cooper <alice@example.test> Alice <test@example.test>\n",
    )
    .unwrap();
    fixture.repo.config().unwrap().set_str("log.date", "iso").unwrap();
    let author = git2::Signature::now("Test", "test@example.test").unwrap();
    fixture.repo.note(&author, &author, None, left, "first\n\nthird\n", false).unwrap();

    let unfiltered = LogFilter::default();
    let by = |author: &str| LogFilter { author: Some(author.to_owned()), ..LogFilter::default() };
    let at = |paths: &[&str]| LogFilter {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        ..LogFilter::default()
    };
    let since = LogFilter { since: Some("@3 +0000".to_owned()), ..LogFilter::default() };
    let until = LogFilter { until: Some("@4 +0000".to_owned()), ..LogFilter::default() };
    let cases = [
        (unfiltered.clone(), vec![]),
        (unfiltered, vec![left]),
        (by("^Alice Cooper"), vec![]),
        (by(r"Cooper\|^Bob"), vec![]),
        (by("Carol (ops) <[[:lower:]]*@"), vec![]),
        (by("^Bob"), vec![left]),
        (since, vec![]),
        (until, vec![]),
        (at(&["a"]), vec![]),
        (at(&["dir"]), vec![]),
        (at(&["a", "dir/b"]), vec![]),
        (at(&["other"]), vec![left]),
    ];
    for indexed in [false, true] {
        if indexed {
            write_commit_graph(&fixture);
        }
        for (filter, hidden) in cases.clone() {
            let case = LogCase { filter, ..LogCase::new(tip, &hidden, None, 0) };
            let commits = assert_log_and_text_match_stock_git(&fixture, &case);
            assert!(commits > 0, "indexed={indexed} {:?}", case.selection());
        }
    }
}

#[test]
fn graph_log_body_cannot_spoof_the_next_commit_boundary() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let next = fixture.commit(2, &[root], "next");
    let tip = fixture.commit(3, &[next], &format!("tip\n\n* commit {next}\nbody"));
    fixture.tip("refs/heads/main", tip);
    let positive = vec![tip.to_string()];
    let head = [tip.to_string()];
    let tail = [next.to_string(), root.to_string()];
    let first = render_stock_log(
        fixture.path(),
        StockLogOptions { graph: true, oneline: false, skip: 0, commits: &head },
        &positive,
        &[],
        &LogFilter::default(),
        GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    let rest = render_stock_log(
        fixture.path(),
        StockLogOptions { graph: true, oneline: false, skip: 1, commits: &tail },
        &positive,
        &[],
        &LogFilter::default(),
        GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    let expected = git_log_output(
        &fixture,
        &["--graph", "--no-decorate", "--topo-order"],
        &LogCase::new(tip, &[], None, 3),
    );
    assert_eq!(format!("{first}{rest}"), expected);
}

#[test]
fn streamed_log_cursor_rejects_a_recomputed_public_checksum() {
    let fixture = Fixture::new();
    let commits = fixture.chain(4);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = vec![commits[3].to_string()];
    let first = store
        .streamed_log_page_with_cursor_budget(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 1 },
            LogPageSelection {
                positive_refs: &positive,
                filter: &LogFilter::default(),
                graph: false,
            },
            git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
            GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    let mut cursor = first.next_cursor.unwrap();
    let fields: Vec<_> = cursor.position.split('-').collect();
    assert_eq!(fields.len(), 3);
    let payload = fields[1]
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect::<Vec<_>>();
    let mut state: serde_json::Value = serde_json::from_slice(&payload).unwrap();
    state["index"] = serde_json::json!(2);
    let payload = serde_json::to_vec(&state).unwrap();
    let payload = payload.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let unsigned = format!("{:016x}-{payload}", 2);
    let mut hasher = Sha256::new();
    for value in [b"gv-log-v9".as_slice(), cursor.snapshot_id.as_bytes(), unsigned.as_bytes()] {
        hasher.update((value.len() as u64).to_be_bytes());
        hasher.update(value);
    }
    let old_checksum =
        hasher.finalize()[..8].iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    cursor.position = format!("{unsigned}-{old_checksum}");
    let result = store.streamed_log_page_with_cursor_budget(
        fixture.path(),
        &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: Some(cursor), limit: 1 },
        LogPageSelection { positive_refs: &positive, filter: &LogFilter::default(), graph: false },
        git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
        GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    );
    assert!(matches!(result, Err(Error::GraphCursorRejected { .. })));
}

fn cursor_state(cursor: &GraphCursor) -> serde_json::Value {
    let payload = cursor.position.split('-').nth(1).unwrap();
    let bytes = payload
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect::<Vec<_>>();
    serde_json::from_slice(&bytes).unwrap()
}

// see NGG-1828
fn resolved_cursor_state(fixture: &Fixture, cursor: &GraphCursor) -> serde_json::Value {
    let state = cursor_state(cursor);
    let Some(name) = state["state_file"].as_str() else {
        return state;
    };
    let path = fixture.repo.commondir().join(STREAMED_CURSOR_STATE_DIR).join(name);
    serde_json::from_slice(&std::fs::read(path).expect("stored cursor state"))
        .expect("decoded cursor state")
}

fn frontier_queue(fixture: &Fixture, cursor: &GraphCursor) -> Vec<String> {
    let state = resolved_cursor_state(fixture, cursor);
    assert!(state.get("next_oid").is_none());
    let walk = &state["walk"];
    let frontier =
        if walk.get("topo").is_some() { &walk["topo"]["stack"] } else { &walk["dated"]["queue"] };
    frontier.as_array().unwrap().iter().map(|oid| oid.as_str().unwrap().to_owned()).collect()
}

fn remove_loose_commit(fixture: &Fixture, oid: Oid) {
    let hex = oid.to_string();
    let path = fixture.repo.path().join("objects").join(&hex[..2]).join(&hex[2..]);
    std::fs::remove_file(&path).unwrap();
    assert!(!path.exists());
}

fn streamed_page(
    store: &GraphPageStore,
    fixture: &Fixture,
    positive: &[String],
    filter: &LogFilter,
    graph: bool,
    cursor: Option<GraphCursor>,
    limit: u32,
) -> GraphPage {
    store
        .streamed_log_page_with_cursor_budget(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor, limit },
            LogPageSelection { positive_refs: positive, filter, graph },
            git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
            GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap()
}

fn page_shas(page: &GraphPage) -> Vec<String> {
    page.nodes.iter().map(|node| node.sha.clone()).collect()
}

fn expected_log(
    fixture: &Fixture,
    positive: &[String],
    filter: &LogFilter,
    graph: bool,
) -> Vec<String> {
    let mut flags = vec!["--format=%H"];
    if graph {
        flags.push("--topo-order");
    }
    let case = LogCase {
        positive: positive.to_vec(),
        hidden: Vec::new(),
        filter: filter.clone(),
        commits: 0,
    };
    git_log_output(fixture, &flags, &case).lines().map(str::to_owned).collect()
}

#[test]
fn deep_log_pages_resume_from_the_frontier_without_walking_emitted_history() {
    const CHAIN_LENGTH: usize = 12;
    const PAGE_LENGTH: u32 = 3;
    let mut resumed = 0;
    for (graph, author) in [(false, None), (false, Some(ALICE)), (true, None), (true, Some(ALICE))]
    {
        let fixture = Fixture::new();
        let mut commits: Vec<Oid> = Vec::with_capacity(CHAIN_LENGTH);
        for index in 0..CHAIN_LENGTH {
            let parents: Vec<Oid> = commits.last().copied().into_iter().collect();
            let name = if index % 2 == 1 { ALICE } else { "Bob" };
            commits.push(fixture.commit_as(index as i64, &parents, "commit", name));
        }
        let tip = *commits.last().unwrap();
        fixture.tip("refs/heads/main", tip);
        let filter = LogFilter { author: author.map(str::to_owned), ..LogFilter::default() };
        let positive = vec![tip.to_string()];
        let expected = expected_log(&fixture, &positive, &filter, graph);
        assert!(expected.len() >= 2 * PAGE_LENGTH as usize);
        let store = GraphPageStore::new_portable(test_limits()).unwrap();
        let first = streamed_page(&store, &fixture, &positive, &filter, graph, None, PAGE_LENGTH);
        assert_eq!(page_shas(&first), expected[..PAGE_LENGTH as usize]);
        let cursor = first.next_cursor.clone().unwrap();
        let last = commits
            .iter()
            .position(|oid| oid.to_string() == first.nodes.last().unwrap().sha)
            .unwrap();
        assert_eq!(frontier_queue(&fixture, &cursor), vec![commits[last - 1].to_string()]);
        for &walked in &commits[last..CHAIN_LENGTH - 1] {
            remove_loose_commit(&fixture, walked);
        }
        let mut shas = page_shas(&first);
        let mut cursor = Some(cursor);
        while let Some(next) = cursor {
            let page =
                streamed_page(&store, &fixture, &positive, &filter, graph, Some(next), PAGE_LENGTH);
            assert!(!page.nodes.is_empty());
            if let Some(following) = &page.next_cursor {
                let head = commits
                    .iter()
                    .position(|oid| oid.to_string() == page.nodes.last().unwrap().sha)
                    .unwrap();
                assert_eq!(
                    frontier_queue(&fixture, following),
                    vec![commits[head - 1].to_string()]
                );
            }
            shas.extend(page_shas(&page));
            cursor = page.next_cursor;
            resumed += 1;
        }
        assert_eq!(shas, expected, "graph={graph} author={author:?}");
    }
    assert!(resumed >= 4);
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
    assert!(GraphPageSession::capture(fixture.path(), test_limits(), || Ok(())).is_err());
}

#[test]
fn solo_filter_is_retained_across_pages_and_other_filter_cursors_are_rejected() {
    let fixture = Fixture::new();
    let chain = fixture.chain(3);
    let other = fixture.commit(8, &[], "other");
    fixture.tip("refs/heads/other", other);
    let filter = shared_types::GraphSeedFilter {
        hidden_refs: vec![],
        solo_ref: Some("refs/heads/main".into()),
    };
    let limits = test_limits();
    let session = GraphPageSession::capture_filtered(
        fixture.path(),
        limits.clone(),
        Some(&filter),
        || Ok(()),
    )
    .unwrap();
    let mut pages = GraphPageStore::new(limits).unwrap();
    let first = pages.insert(session, 1).unwrap();
    assert_eq!(first.nodes.len(), 1);
    assert!(first.has_more);
    let cursor = first.next_cursor.unwrap();
    assert!(matches!(
        pages.page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                cursor: Some(cursor.clone()),
                seed_filter: None,
                limit: 3
            },
        ),
        Err(Error::GraphCursorRejected { .. })
    ));
    let rest = pages
        .page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                cursor: Some(cursor),
                seed_filter: Some(filter),
                limit: 3,
            },
        )
        .unwrap();
    assert_eq!(rest.nodes.len() + first.nodes.len(), chain.len());
    assert_eq!(rest.nodes.len(), 2);
    assert!(rest.nodes.iter().all(|node| node.sha != other.to_string()));
}

#[test]
fn hide_suppresses_worktree_head_and_remote_symbolic_alias_seeds() {
    let fixture = Fixture::new();
    let chain = fixture.chain(2);
    let other = fixture.commit(8, &[], "other");
    fixture.tip("refs/heads/other", other);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let branch = fixture.repo.find_reference("refs/heads/other").unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&branch));
    let parent = tempfile::tempdir().unwrap();
    fixture.repo.worktree("other", &parent.path().join("other"), Some(&options)).unwrap();
    fixture.tip("refs/remotes/origin/other", other);
    fixture
        .repo
        .reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/other",
            true,
            "fixture",
        )
        .unwrap();
    let filter = shared_types::GraphSeedFilter {
        hidden_refs: vec!["refs/heads/other".into(), "refs/remotes/origin/other".into()],
        solo_ref: None,
    };
    let snapshot =
        git_engine::capture_commit_graph_refs_filtered(fixture.path(), Some(&filter)).unwrap();
    assert_eq!(snapshot.tips().len(), 2);
    let nodes =
        git_engine::get_commit_graph_from_snapshot_with_cache(&snapshot, vec![]).unwrap().nodes;
    assert_eq!(nodes.len(), chain.len());
    assert!(nodes.iter().all(|node| node.sha != other.to_string()));
}

fn case_page(
    store: &GraphPageStore,
    fixture: &Fixture,
    case: &LogCase,
    graph: bool,
    cursor: Option<GraphCursor>,
    limit: u32,
) -> Result<GraphPage, Error> {
    store.streamed_log_page_with_cursor_budget(
        fixture.path(),
        &GraphPageRequest { pinned_sha: None, seed_filter: case.seed_filter(), cursor, limit },
        LogPageSelection { positive_refs: &case.positive, filter: &case.filter, graph },
        git_engine::MAX_STREAMED_LOG_CURSOR_BYTES,
        GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
}

#[test]
fn filtered_graph_keeps_side_branch_parent_and_hides_hidden_ancestor() {
    const ROOT_TIME: i64 = 1;
    const SKEWED_HIDDEN_CHILD_TIME: i64 = 2;
    const VISIBLE_PARENT_TIME: i64 = 3;
    const HIDDEN_PARENT_TIME: i64 = 4;
    const ORDERED_HIDDEN_CHILD_TIME: i64 = 5;
    const TIP_TIME: i64 = 6;
    for hidden_child_time in [ORDERED_HIDDEN_CHILD_TIME, SKEWED_HIDDEN_CHILD_TIME] {
        let fixture = Fixture::new();
        let root = fixture.commit(ROOT_TIME, &[], "root");
        let visible = fixture.commit(VISIBLE_PARENT_TIME, &[root], "visible parent");
        let hidden_parent = fixture.commit(HIDDEN_PARENT_TIME, &[root], "hidden parent");
        let hidden_child = fixture.commit(hidden_child_time, &[hidden_parent], "hidden child");
        let tip = fixture.commit(TIP_TIME, &[visible, hidden_parent], "tip");
        fixture.tip("refs/heads/main", tip);
        fixture.tip("refs/heads/hidden", hidden_child);
        let case = LogCase::new(tip, &[hidden_child], None, 1);
        let store = GraphPageStore::new_portable(test_limits()).unwrap();
        let page = case_page(&store, &fixture, &case, true, None, 1).unwrap();
        assert_eq!(page.nodes.len(), 1);
        assert_eq!(page.nodes[0].parents, vec![visible.to_string(), hidden_parent.to_string()]);
        let rendered = git_engine::render_graph_page_with_details(
            fixture.path(),
            None,
            &page,
            true,
            &case.hidden,
            &case.filter,
            test_limits().parent_walk_options(GitEnvironmentPolicy::ScrubInherited),
        )
        .unwrap();
        assert_eq!(rendered.resolved_parents, vec![vec![visible.to_string()]]);
    }
}

fn collect_filtered_from_cursor(
    store: &GraphPageStore,
    fixture: &Fixture,
    case: &LogCase,
    graph: bool,
    mut cursor: Option<GraphCursor>,
    limit: u32,
) -> Vec<String> {
    let mut shas = Vec::new();
    loop {
        let page = case_page(store, fixture, case, graph, cursor, limit).unwrap();
        shas.extend(page_shas(&page));
        assert!(shas.len() <= case.commits);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break shas;
        }
    }
}

#[test]
fn skewed_frontier_keeps_an_older_emitted_ancestor() {
    const COMMITS: usize = 4;
    const FIRST_PAGE: u32 = 3;
    const FOLLOWING_PAGE: u32 = 1;
    let fixture = Fixture::new();
    let ancestor = fixture.commit(1, &[], "ancestor");
    let frontier = fixture.commit(5, &[ancestor], "frontier");
    let newer_parent = fixture.commit(10, &[], "newer parent");
    let merge = fixture.commit(0, &[newer_parent, frontier], "merge");
    fixture.tip("refs/heads/main", merge);
    fixture.tip("refs/heads/ancestor", ancestor);
    let case = LogCase::tips(&[ancestor, merge], &[], None, COMMITS);
    let expected: Vec<String> =
        git_log_output(&fixture, &["--format=%H"], &case).lines().map(str::to_owned).collect();
    assert_eq!(
        expected,
        vec![
            ancestor.to_string(),
            merge.to_string(),
            newer_parent.to_string(),
            frontier.to_string(),
        ]
    );
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = case_page(&store, &fixture, &case, false, None, FIRST_PAGE).unwrap();
    assert_eq!(page_shas(&first), expected[..FIRST_PAGE as usize]);
    let cursor = first.next_cursor.as_ref().unwrap();
    assert!(resolved_cursor_state(&fixture, cursor)["walk"].get("dated").is_some());
    assert!(
        resolved_cursor_state(&fixture, cursor)["walk"]["dated"]["seen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry[0] == ancestor.to_string())
    );
    let mut actual = page_shas(&first);
    actual.extend(collect_filtered_from_cursor(
        &store,
        &fixture,
        &case,
        false,
        first.next_cursor,
        FOLLOWING_PAGE,
    ));
    assert_eq!(actual, expected);
}

#[test]
fn frontier_over_the_cursor_budget_replays_to_completion() {
    let fixture = Fixture::new();
    let left = fixture.commit(0, &[], "left");
    let right = fixture.commit(0, &[], "right");
    let merge = fixture.commit(GRAPH_SEED_TIP_BUDGET as i64 + 1, &[left, right], "merge");
    let mut positive = vec![merge.to_string()];
    for index in 1..GRAPH_SEED_TIP_BUDGET {
        positive.push(fixture.commit(index as i64, &[], &format!("root {index}")).to_string());
    }
    assert_eq!(positive.len(), GRAPH_SEED_TIP_BUDGET);
    let case = LogCase { positive, hidden: Vec::new(), filter: LogFilter::default(), commits: 0 };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let expected: Vec<String> =
        git_log_output(&fixture, &["--format=%H"], &case).lines().map(str::to_owned).collect();
    assert_eq!(expected.len(), GRAPH_SEED_TIP_BUDGET + 2);
    let case = LogCase { commits: expected.len(), ..case };
    let first = case_page(&store, &fixture, &case, false, None, 1).unwrap();
    let cursor = first.next_cursor.as_ref().unwrap();
    assert!(cursor.position.len() < CURSOR_INPUT_BOUND);
    assert_eq!(resolved_cursor_state(&fixture, cursor)["walk"], "replay");
    let mut actual = page_shas(&first);
    actual.extend(collect_filtered_from_cursor(
        &store,
        &fixture,
        &case,
        false,
        first.next_cursor,
        2_048,
    ));
    assert_eq!(actual, expected);
}
