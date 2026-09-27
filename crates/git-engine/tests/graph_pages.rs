use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::time::Duration;

use git2::{ObjectType, Oid, Repository};
use git_engine::{
    pin_requires_reserved_lane, render_stock_log, GraphPageLimits, GraphPageSession,
    GraphPageStore, LogFilter, LogPageSelection, PinLaneWindow, StockLogOptions,
};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{GraphCursor, GraphPage, GraphPageRequest, GraphSeedFilter, GraphTruncation};
use tempfile::TempDir;

const STOCK_LOG_SCRUBBED_ENVIRONMENT: [&str; 23] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GRAFT_FILE",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_SHALLOW_FILE",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
    "EMAIL",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

const GRAPH_SEED_TIP_BUDGET: usize = 10_000;
const NEGATIVE_ONLY_LOG_CHECKPOINTS: usize = 2;
const NEGATIVE_ONLY_CHAIN_LENGTH: usize = 257;
const WIDE_GRAPH_BRANCHES: usize = 600;
const WIDE_GRAPH_PAGE_NODES: u32 = 300;
const GRAPH_RESPONSE_ENVELOPE_BYTES: usize = 1024;
const OVERSIZED_LOG_COMMITS: usize = 50;
const OVERSIZED_LOG_MESSAGE_BYTES: usize = 800 * 1024;
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;
const ALICE: &str = "Alice";
const BOB: &str = "Bob";
const DEEP_PAGE_LIMIT: u32 = 2;
const MIN_DEEP_PAGES: usize = 3;
const CURSOR_INPUT_BOUND: usize = 1024 * 1024;
const MAX_TEST_SEEN: usize = 256;
const MULTI_NODE_RESPONSE_BYTES: usize = 2 * GRAPH_RESPONSE_ENVELOPE_BYTES;
const NEAR_CAP_HIDDEN_REFS: usize = GRAPH_SEED_TIP_BUDGET - 1;
const HIDDEN_REF_COMPONENT_BYTES: usize = 210;
const INCREMENTAL_GRAPH_POPULATION: usize = 1_025;
const INCREMENTAL_GRAPH_PAGE_LIMIT: u32 = 32;
const MAX_FIRST_GRAPH_CHECKPOINTS: usize = 96;
const FULL_WIDE_PAGE: u32 = 512;
const FULL_WIDE_FRONTIER: usize = 1_024;
const SINGLE_REACHABILITY_WALK: usize = 1;
const PIN_WALK_WINDOW: usize = 48;
const ROOT_BOUND_TIPS: usize = 3_000;
const ROOT_WALK_CHECKPOINT_INTERVAL: usize = 256;
const ROOT_BOUND_CHAIN: usize = (MAX_RESUMED_ROOT_CHECKPOINTS + 1) * ROOT_WALK_CHECKPOINT_INTERVAL;
const ROOT_BOUND_PAGE: u32 = 8;
const MAX_RESUMED_ROOT_CHECKPOINTS: usize = 128;
const ROOT_WALK_BUDGET: usize = 200_000;
const OVER_BUDGET_CHAIN: usize = ROOT_WALK_BUDGET + 2;
const SHARED_ROOT_CHAIN: usize = 4_096;
const SHARED_ROOT_TIPS: usize = 128;
const MAX_SHARED_ROOT_STEPS: usize = SHARED_ROOT_CHAIN + 2 * SHARED_ROOT_TIPS;
const MAX_DATED_FRONTIER_TIPS: usize = 4_096;
const FULL_ROOTED_FRONTIER_TIPS: usize = MAX_DATED_FRONTIER_TIPS + 1;
const PIN_WALK_WIDE_TIPS: usize = 128;
const PIN_WALK_WIDE_PARENTS: usize = 128;
const ENCODED_ROOTED_FRONTIER_TIPS: usize = 4_000;
const MAX_ENCODED_ROOT_WALK_STEPS: usize =
    2 * ENCODED_ROOTED_FRONTIER_TIPS - ROOT_WALK_CHECKPOINT_INTERVAL / 8;
const RESPONSE_BOUND_ROOTED_FRONTIER_TIPS: usize = 3_940;
const RESPONSE_BOUND_FIRST_MESSAGE_BYTES: usize = 32 * 1024;
const BATCHED_GRAPH_CHAIN_LENGTH: usize = 600;
const BATCHED_GRAPH_PAGE_LIMIT: u32 = 256;
const MAX_BATCHED_GRAPH_GIT_PROCESSES: usize = 24;
const MAX_BATCHED_GRAPH_ANCESTRY_QUERIES: usize = 12;
const BOUNDED_FILTERED_CHAIN_LENGTH: usize = 5_000;
const BOUNDED_FILTERED_PAGE_LIMIT: u32 = 8;
const MAX_BOUNDED_FILTERED_RECORDS: usize = BOUNDED_FILTERED_CHAIN_LENGTH / 3;
const CONVERGED_FILTERED_PARENTS: usize = 64;
const CONVERGED_FILTERED_CHAIN: usize = 256;
const UNMATCHED_SHARED_ROOTS: usize = 12;
const DELAYED_GRAPH_BRANCH_LENGTH: usize = 512;
const MAX_DELAYED_GRAPH_PARENT_RECORDS: usize = 64;
const SHARED_SECOND_PARENT_ROOTS: usize = 9;
const OVER_BUDGET_EQUAL_DATE_MERGES: usize = 65;
const AMBIGUOUS_ROOT_PAGE_MULTIPLIER: u32 = 4;
const DISTANT_MERGE_CHAIN_LENGTH: usize = 10_001;
const DISTANT_SHARED_MATCH_CHAIN_LENGTH: usize = 20_000;
const SHARED_MERGE_CHAIN_LENGTH: usize = 10_000;
const SHARED_MERGE_STRESS_CHAIN_LENGTH: usize = 2 * SHARED_MERGE_CHAIN_LENGTH;
const SHARED_MERGE_ROOTS: usize = 128;
const SHARED_MERGE_DISTINCT_MATCHES: usize = 2;
const SHARED_UNCACHED_CHAIN_LENGTH: usize = 1_000;
const SHARED_UNCACHED_SIDE_TIME: i64 = (SHARED_UNCACHED_CHAIN_LENGTH / 2) as i64;
const SHARED_ENTRY_ROOTS: usize = 2;
const SHARED_UNCACHED_MERGE_COUNT: usize = 1;
const MAX_SHARED_UNCACHED_VISITS_PER_ROOT: usize = 6;
const LAZY_MATCH_HISTORY_LENGTH: usize = 2_048;
const MAX_LAZY_MATCH_RECORDS: usize = LAZY_MATCH_HISTORY_LENGTH / 2;
const LAST_EARLY_MATCH_COUNT: usize = 2;
const SHARED_INDEPENDENT_BRANCHES: usize = 128;
const SHARED_INDEPENDENT_BRANCH_LENGTH: usize = 8;
const DISTANT_MERGE_INTERVAL: usize = 1_024;
const DISTANT_FILTERED_BRANCH_LENGTH: usize = 5_001;
const DISTANT_FILTERED_BRANCHES: usize = 2;
const RANDOM_GRAPH_HISTORY_COUNT: usize = 366;
const RANDOM_GRAPH_COMMITS: usize = 12;
const RANDOM_GRAPH_FIRST_SEED: u64 = 1;
const RANDOM_GRAPH_MULTIPLIER: u64 = 6_364_136_223_846_793_005;
const RANDOM_GRAPH_INCREMENT: u64 = 1_442_695_040_888_963_407;
const RANDOM_GRAPH_MERGE_STEP: usize = 4;
const RANDOM_GRAPH_OCTOPUS_STEP: usize = 7;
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
        GraphPageSession::capture(
            self.path(),
            limits,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap()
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
                index as i64 - RANDOM_GRAPH_DATE_OFFSET
            } else {
                index as i64
            };
            commits.push(fixture.commit(time, &parents, &format!("random {seed} {index}")));
        }
        let main = commits[RANDOM_GRAPH_COMMITS - 1];
        let side_parent =
            commits[(next_graph_random(&mut state) as usize) % (RANDOM_GRAPH_COMMITS - 1)];
        let side = fixture.commit(
            RANDOM_GRAPH_COMMITS as i64 - RANDOM_GRAPH_DATE_OFFSET,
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

#[test]
fn graph_root_on_left_collapses_the_right_lane_like_stock_git() {
    const EXPECTED_COMMITS: usize = 3;
    let fixture = Fixture::new();
    let left_root = fixture.commit(4, &[], "left root");
    let right_root = fixture.commit(2, &[], "right root");
    let right_tip = fixture.commit(3, &[right_root], "right tip");
    fixture.tip("refs/heads/left", left_root);
    fixture.tip("refs/heads/right", right_tip);
    assert_paged_log_matches_unpaged(
        &fixture,
        &LogCase::tips(&[left_root, right_tip], &[], None, EXPECTED_COMMITS),
    );
}

#[test]
fn graph_root_on_right_does_not_collapse_the_left_lane() {
    const EXPECTED_COMMITS: usize = 4;
    let fixture = Fixture::new();
    let left_root = fixture.commit(1, &[], "left root");
    let left_tip = fixture.commit(6, &[left_root], "left tip");
    let right_root = fixture.commit(5, &[], "right root");
    let left_sibling = fixture.commit(4, &[left_root], "left sibling");
    fixture.tip("refs/heads/left", left_tip);
    fixture.tip("refs/heads/right", right_root);
    fixture.tip("refs/heads/sibling", left_sibling);
    let case = LogCase::tips(&[left_tip, right_root, left_sibling], &[], None, EXPECTED_COMMITS);
    let order = git_log_output(&fixture, &["--format=%H", "--topo-order"], &case);
    assert_eq!(
        order.lines().map(str::to_owned).collect::<Vec<_>>(),
        vec![
            left_tip.to_string(),
            right_root.to_string(),
            left_sibling.to_string(),
            left_root.to_string()
        ]
    );
    assert_paged_log_matches_unpaged(&fixture, &case);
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
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .unwrap();
    }
    nodes
}

#[test]
fn log_graph_order_parses_rev_list_oid_lines() {
    let fixture = Fixture::new();
    let commits = fixture.chain(2);
    let positive = vec![commits[1].to_string()];
    let limits = test_limits();
    let session = GraphPageSession::capture_for_log(
        fixture.path(),
        limits.clone(),
        1,
        None,
        LogPageSelection { positive_refs: &positive, filter: &LogFilter::default(), graph: true },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(session.node_count(), commits.len());
    let mut store = GraphPageStore::new(limits).unwrap();
    let first = store.insert(session, 1).unwrap();
    assert_eq!(page_shas(&first), vec![commits[1].to_string()]);
    let second = store
        .log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: first.next_cursor,
                limit: 1,
            },
            &positive,
            &LogFilter::default(),
            true,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert_eq!(page_shas(&second), vec![commits[0].to_string()]);
    assert!(!second.has_more);
}

#[test]
fn desktop_graph_first_page_walks_only_its_boundary_and_resumes_captured_tips() {
    let fixture = Fixture::new();
    let commits = fixture.chain(INCREMENTAL_GRAPH_POPULATION);
    assert_eq!(commits.len(), INCREMENTAL_GRAPH_POPULATION);
    assert!(commits.len() > MAX_FIRST_GRAPH_CHECKPOINTS);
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || {
                checkpoints += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(page.nodes.len(), INCREMENTAL_GRAPH_PAGE_LIMIT as usize);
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
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
    }
    assert_eq!(actual.len(), commits.len());
    assert_eq!(actual, commits.iter().rev().map(Oid::to_string).collect::<Vec<_>>());
}

#[test]
fn desktop_graph_first_page_with_a_deep_pin_walks_only_its_boundary() {
    let fixture = Fixture::new();
    let commits = fixture.chain(INCREMENTAL_GRAPH_POPULATION);
    assert_eq!(commits.len(), INCREMENTAL_GRAPH_POPULATION);
    let pin = commits[1].to_string();
    let limits = GraphPageLimits { max_nodes: INCREMENTAL_GRAPH_POPULATION, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let mut checkpoints = 0;
    let mut page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(pin),
                cursor: None,
                limit: INCREMENTAL_GRAPH_PAGE_LIMIT,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || {
                checkpoints += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(page.nodes.len(), INCREMENTAL_GRAPH_PAGE_LIMIT as usize);
    assert!(page.has_more);
    assert!(checkpoints >= page.nodes.len());
    assert!(checkpoints <= MAX_FIRST_GRAPH_CHECKPOINTS);
    assert_eq!(page.layout[0].lane, 0);
    while let Some(cursor) = page.next_cursor {
        page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: Some(commits[1].to_string()),
                    cursor: Some(cursor),
                    limit: INCREMENTAL_GRAPH_PAGE_LIMIT,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        if let Some(index) = page.nodes.iter().position(|node| node.sha == commits[1].to_string()) {
            assert_eq!(page.layout[index].lane, 0);
            return;
        }
    }
    panic!("pinned commit was not found in the loaded window");
}

#[cfg(unix)]
#[test]
fn desktop_graph_deep_pin_counts_first_page_walk() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::desktop_graph_deep_pin_count_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_GRAPH_COUNT_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn desktop_graph_deep_pin_count_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_GRAPH_COUNT_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let commits = fixture.chain(INCREMENTAL_GRAPH_POPULATION);
    assert_eq!(commits.len(), INCREMENTAL_GRAPH_POPULATION);
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("walked");
    let script = "#!/bin/sh\ncase \"$1\" in\n  log|rev-list)\n    output=$(mktemp \"${GV_GRAPH_COUNT_FILE}.XXXXXX\") || exit 1\n    \"$GV_GRAPH_REAL_GIT\" \"$@\" > \"$output\"\n    status=$?\n    wc -l < \"$output\" >> \"$GV_GRAPH_COUNT_FILE\"\n    cat \"$output\"\n    rm \"$output\"\n    exit $status\n    ;;\nesac\nexec \"$GV_GRAPH_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_GRAPH_REAL_GIT", git);
    std::env::set_var("GV_GRAPH_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(commits[1].to_string()),
                cursor: None,
                limit: INCREMENTAL_GRAPH_PAGE_LIMIT,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(page.nodes.len(), INCREMENTAL_GRAPH_PAGE_LIMIT as usize);
    let reads = std::fs::read_to_string(&counts)
        .unwrap()
        .lines()
        .map(|line| line.trim().parse::<usize>().unwrap())
        .sum::<usize>();
    assert!(reads >= page.nodes.len());
    assert!(reads <= MAX_FIRST_GRAPH_CHECKPOINTS, "read {reads} commits");
}

#[test]
fn deep_pin_lookup_walks_at_most_the_first_page_boundary() {
    let fixture = Fixture::new();
    let commits = fixture.chain(INCREMENTAL_GRAPH_POPULATION);
    assert_eq!(commits.len(), INCREMENTAL_GRAPH_POPULATION);
    assert!(commits.len() > PIN_WALK_WINDOW);
    let limits = GraphPageLimits { max_nodes: PIN_WALK_WINDOW, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(commits[1].to_string()),
                cursor: None,
                limit: INCREMENTAL_GRAPH_PAGE_LIMIT,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(page.nodes.len(), INCREMENTAL_GRAPH_PAGE_LIMIT as usize);
    assert_eq!(page.layout[0].lane, 0);
    let mut visited = 0;
    let page_oids = commits
        .iter()
        .rev()
        .take(INCREMENTAL_GRAPH_PAGE_LIMIT as usize + 1)
        .copied()
        .collect::<Vec<_>>();
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[*commits.last().unwrap()],
        *commits.last().unwrap(),
        commits[1],
        PinLaneWindow {
            page_limit: INCREMENTAL_GRAPH_PAGE_LIMIT as usize,
            node_limit: PIN_WALK_WINDOW,
            page_oids: &page_oids,
        },
        |_| {
            visited += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(visited, INCREMENTAL_GRAPH_PAGE_LIMIT as usize + 1);
}

#[test]
fn pinned_lookup_loads_only_the_first_page_with_a_deep_separate_branch() {
    const SEPARATE_BRANCH_DEPTH: usize = 512;
    const MAIN_TIME_OFFSET: i64 = 10_000;

    let fixture = Fixture::new();
    let mut separate = fixture.commit(1, &[], "separate root");
    let pin = separate;
    for index in 0..SEPARATE_BRANCH_DEPTH {
        separate = fixture.commit(index as i64 + 2, &[separate], "separate");
    }
    let mut main = vec![fixture.commit(MAIN_TIME_OFFSET, &[], "main root")];
    for index in 0..=PIN_WALK_WINDOW {
        main.push(fixture.commit(
            MAIN_TIME_OFFSET + index as i64 + 1,
            std::slice::from_ref(main.last().unwrap()),
            "main",
        ));
    }
    let page_oids = main.iter().rev().take(PIN_WALK_WINDOW + 1).copied().collect::<Vec<_>>();
    let main_tip = *main.last().unwrap();
    let mut loaded = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[main_tip, separate],
        main_tip,
        pin,
        PinLaneWindow {
            page_limit: PIN_WALK_WINDOW,
            node_limit: test_limits().max_nodes,
            page_oids: &page_oids,
        },
        |_| {
            loaded += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(loaded, PIN_WALK_WINDOW + 1);
    assert!(loaded < SEPARATE_BRANCH_DEPTH);
}

#[test]
fn pinned_lookup_loads_only_page_tips_when_refs_are_wide() {
    let fixture = Fixture::new();
    let tips = (0..PIN_WALK_WIDE_TIPS)
        .map(|index| fixture.commit(index as i64, &[], "tip"))
        .collect::<Vec<_>>();
    assert_eq!(tips.len(), PIN_WALK_WIDE_TIPS);
    let first = tips[PIN_WALK_WIDE_TIPS - 1];
    let lookahead = tips[PIN_WALK_WIDE_TIPS - 2];
    let mut loaded = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &tips,
        first,
        tips[0],
        PinLaneWindow {
            page_limit: 1,
            node_limit: test_limits().max_nodes,
            page_oids: &[first, lookahead],
        },
        |_| {
            loaded += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(loaded, 2);
}

#[test]
fn pinned_merge_parent_loads_only_page_parents_without_reserving_when_merge_is_wide() {
    let fixture = Fixture::new();
    let parents = (0..PIN_WALK_WIDE_PARENTS)
        .map(|index| fixture.commit(index as i64, &[], "parent"))
        .collect::<Vec<_>>();
    assert_eq!(parents.len(), PIN_WALK_WIDE_PARENTS);
    let merge = fixture.commit(PIN_WALK_WIDE_PARENTS as i64, &parents, "merge");
    let lookahead = parents[PIN_WALK_WIDE_PARENTS - 1];
    let mut loaded = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[merge],
        merge,
        lookahead,
        PinLaneWindow {
            page_limit: 1,
            node_limit: test_limits().max_nodes,
            page_oids: &[merge, lookahead],
        },
        |_| {
            loaded += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(loaded, 2);
}

#[test]
fn pinned_ancestor_with_newer_date_stays_on_first_parent_lane() {
    let fixture = Fixture::new();
    let ancestor = fixture.commit(100, &[], "ancestor");
    let descendant = fixture.commit(1, &[ancestor], "descendant");
    let side = fixture.commit(0, &[], "side");
    fixture.tip("refs/heads/main", descendant);
    fixture.tip("refs/heads/ancestor", ancestor);
    fixture.tip("refs/heads/side", side);
    let mut loaded = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[descendant, ancestor, side],
        descendant,
        ancestor,
        PinLaneWindow {
            page_limit: 2,
            node_limit: test_limits().max_nodes,
            page_oids: &[descendant, ancestor, side],
        },
        |_| {
            loaded += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(loaded, 3);
}

#[test]
fn pinned_lookup_finds_visible_branch_without_ref_tips_in_page() {
    let fixture = Fixture::new();
    let main = fixture.commit(10, &[], "visible main");
    let pin = fixture.commit(9, &[], "visible pin");
    let other = fixture.commit(8, &[], "visible other");
    let main_tip = fixture.commit(12, &[main], "filtered main tip");
    let pin_tip = fixture.commit(11, &[pin], "filtered pin tip");
    let other_tip = fixture.commit(10, &[other], "filtered other tip");
    fixture.tip("refs/heads/main", main_tip);
    fixture.tip("refs/heads/pinned", pin_tip);
    fixture.tip("refs/heads/other", other_tip);
    let mut loaded = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[main_tip, pin_tip, other_tip],
        main,
        pin,
        PinLaneWindow {
            page_limit: 2,
            node_limit: test_limits().max_nodes,
            page_oids: &[main, pin, other],
        },
        |_| {
            loaded += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(reserve);
    assert_eq!(loaded, 2);
}

#[test]
fn pinned_branch_on_first_page_lookahead_counts_loaded_commits() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let mut tip = root;
    let mut main = Vec::new();
    for index in 0..PIN_WALK_WINDOW {
        tip = fixture.commit(index as i64 + 3, &[tip], "main");
        main.push(tip);
    }
    fixture.tip("refs/heads/main", tip);
    fixture.tip("refs/heads/pinned", pinned);
    let mut page_oids = main.into_iter().rev().collect::<Vec<_>>();
    page_oids.push(pinned);
    let mut visited = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[tip, pinned],
        tip,
        pinned,
        PinLaneWindow {
            page_limit: PIN_WALK_WINDOW,
            node_limit: test_limits().max_nodes,
            page_oids: &page_oids,
        },
        |_| {
            visited += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(reserve);
    assert_eq!(visited, PIN_WALK_WINDOW + 1);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(pinned.to_string()),
                cursor: None,
                limit: PIN_WALK_WINDOW as u32,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(page.nodes.len(), PIN_WALK_WINDOW);
    assert_ne!(page.layout[0].lane, 0);
}

#[test]
fn deep_branch_pin_beyond_lookahead_does_not_reserve_lane() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let first = fixture.commit(3, &[root], "first");
    let second = fixture.commit(4, &[first], "second");
    let third = fixture.commit(5, &[second], "third");
    fixture.tip("refs/heads/main", third);
    fixture.tip("refs/heads/pinned", pinned);
    let mut visited = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &[third, pinned],
        third,
        pinned,
        PinLaneWindow { page_limit: 1, node_limit: 5, page_oids: &[third, second] },
        |_| {
            visited += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(visited, 2);
    let outside = pin_requires_reserved_lane(
        &fixture.repo,
        &[third, pinned],
        third,
        pinned,
        PinLaneWindow { page_limit: 1, node_limit: 3, page_oids: &[third, second] },
        |_| Ok(()),
    )
    .unwrap();
    assert!(!outside);
}

#[test]
fn short_first_branch_does_not_reserve_a_pin_beyond_the_global_node_window() {
    const NODE_WINDOW: usize = 4;
    const PAGE_WINDOW: usize = 5;
    const LONG_BRANCH_LENGTH: usize = 5;

    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let first = fixture.commit(100, &[root], "short first branch");
    let mut second = root;
    for index in 0..LONG_BRANCH_LENGTH {
        second = fixture.commit(index as i64 + 3, &[second], "long second branch");
    }
    fixture.tip("refs/heads/first", first);
    fixture.tip("refs/heads/second", second);
    fixture.tip("refs/heads/pinned", pinned);

    let tips = [first, second, pinned];
    let mut visited = 0;
    let reserve = pin_requires_reserved_lane(
        &fixture.repo,
        &tips,
        first,
        pinned,
        PinLaneWindow { page_limit: PAGE_WINDOW, node_limit: NODE_WINDOW, page_oids: &[first] },
        |_| {
            visited += 1;
            Ok(())
        },
    )
    .unwrap();
    assert!(!reserve);
    assert_eq!(visited, 1);

    let limits = GraphPageLimits { max_nodes: NODE_WINDOW, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(pinned.to_string()),
                cursor: None,
                limit: PAGE_WINDOW as u32,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(page.nodes.len(), NODE_WINDOW);
    assert_eq!(page.nodes[0].sha, first.to_string());
    assert_eq!(page.layout[0].lane, 0);
}

#[test]
fn desktop_graph_pages_follow_stock_topological_order_with_clock_skew() {
    let fixture = Fixture::new();
    let root = fixture.commit(100, &[], "root");
    let left = fixture.commit(1, &[root], "left");
    let right = fixture.commit(200, &[root], "right");
    let merge = fixture.commit(2, &[left, right], "merge");
    fixture.tip("refs/heads/main", merge);
    let output = Command::new("git")
        .args(["-C", fixture.path(), "log", "--topo-order", "--format=%H", "--all"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let expected =
        String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(expected.len(), 4);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let mut cursor = None;
    let mut actual = Vec::new();
    loop {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor, limit: 1 },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        actual.extend(page.nodes.into_iter().map(|node| node.sha));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(actual, expected);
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(second.nodes[0].sha, pinned.to_string());
    assert_eq!(second.layout[0].lane, 0);
}

#[test]
fn desktop_graph_does_not_reserve_a_lane_for_a_pin_beyond_lookahead() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let first = fixture.commit(3, &[root], "first");
    let second = fixture.commit(4, &[first], "second");
    let third = fixture.commit(5, &[second], "third");
    fixture.tip("refs/heads/main", third);
    fixture.tip("refs/heads/pinned", pinned);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let mut cursor = None;
    let mut pages = Vec::new();
    loop {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: Some(pinned.to_string()),
                    cursor,
                    limit: 1,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        cursor = page.next_cursor.clone();
        pages.push(page);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages.len(), 5);
    assert_eq!(pages[0].nodes[0].sha, third.to_string());
    assert_eq!(pages[1].nodes[0].sha, second.to_string());
    assert_eq!(pages[2].nodes[0].sha, first.to_string());
    assert_eq!(pages[3].nodes[0].sha, pinned.to_string());
    assert_eq!(pages[0].layout[0].lane, 0);
    assert_eq!(pages[0].layout[0].edges[0].parent_sha, second.to_string());
    assert_eq!(pages[0].layout[0].edges[0].parent_lane, pages[1].layout[0].lane);
    assert_eq!(pages[1].layout[0].edges[0].parent_sha, first.to_string());
    assert_eq!(pages[1].layout[0].edges[0].parent_lane, pages[2].layout[0].lane);
}

#[test]
fn desktop_graph_loads_a_merge_second_parent_pin_beyond_lookahead() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let first_parent = fixture.commit(2, &[root], "first");
    let pinned = fixture.commit(3, &[root], "pinned");
    let merge = fixture.commit(4, &[first_parent, pinned], "merge");
    fixture.tip("refs/heads/main", merge);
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(first.nodes[0].sha, merge.to_string());
    assert_eq!(first.layout[0].lane, 0);
    let mut cursor = first.next_cursor;
    while let Some(next) = cursor {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: Some(pinned.to_string()),
                    cursor: Some(next),
                    limit: 1,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        if page.nodes[0].sha == pinned.to_string() {
            return;
        }
        cursor = page.next_cursor;
    }
    panic!("pinned merge parent was not loaded");
}

#[test]
fn desktop_graph_duplicate_tips_do_not_exclude_a_loaded_pin() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let branch = fixture.commit(3, &[root], "branch");
    let tip = fixture.commit(4, &[branch], "tip");
    fixture.tip("refs/heads/main", tip);
    fixture.tip("refs/heads/copy", tip);
    fixture.tip("refs/heads/pinned", pinned);
    let limits = GraphPageLimits { max_nodes: 4, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let mut cursor = None;
    let mut pages = Vec::new();
    loop {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: Some(pinned.to_string()),
                    cursor,
                    limit: 1,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        cursor = page.next_cursor.clone();
        pages.push(page);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages.len(), 4);
    assert_eq!(pages[0].nodes[0].sha, tip.to_string());
    assert_eq!(pages[0].layout[0].lane, 0);
    assert!(pages.iter().any(|page| page.nodes[0].sha == pinned.to_string()));
}

#[test]
fn desktop_graph_pins_an_uppercase_full_oid() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let newer = fixture.commit(3, &[root], "newer");
    fixture.tip("refs/heads/pinned", pinned);
    fixture.tip("refs/heads/newer", newer);
    let uppercase_pin = pinned.to_string().to_uppercase();
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let first = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(uppercase_pin.clone()),
                cursor: None,
                limit: 1,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(first.nodes[0].sha, newer.to_string());
    assert_ne!(first.layout[0].lane, 0);
    let second = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: Some(uppercase_pin),
                cursor: first.next_cursor,
                limit: 1,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(second.nodes[0].sha, pinned.to_string());
    assert_eq!(second.layout[0].lane, 0);
}

#[test]
fn desktop_graph_keeps_a_pin_beyond_the_node_window_out_of_the_page() {
    let fixture = Fixture::new();
    let commits = fixture.chain(5);
    assert_eq!(commits.len(), 5);
    let limits = GraphPageLimits { max_nodes: 3, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let mut cursor = None;
    let mut layouts = Vec::new();
    loop {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: Some(commits[0].to_string()),
                    cursor,
                    limit: 1,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        layouts.extend(page.layout);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(layouts.len(), 3);
    assert!(layouts.iter().all(|row| row.lane == 0));
}

#[test]
fn desktop_graph_does_not_reserve_a_deep_branch_pin_beyond_the_node_window() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned = fixture.commit(2, &[root], "pinned");
    let first = fixture.commit(3, &[root], "first");
    let second = fixture.commit(4, &[first], "second");
    let third = fixture.commit(5, &[second], "third");
    fixture.tip("refs/heads/main", third);
    fixture.tip("refs/heads/pinned", pinned);
    let limits = GraphPageLimits { max_nodes: 3, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let mut cursor = None;
    let mut pages = Vec::new();
    loop {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: Some(pinned.to_string()),
                    cursor,
                    limit: 1,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        cursor = page.next_cursor.clone();
        pages.push(page);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages.len(), 3);
    assert_eq!(page_shas(&pages[0]), vec![third.to_string()]);
    assert_eq!(page_shas(&pages[1]), vec![second.to_string()]);
    assert_eq!(page_shas(&pages[2]), vec![first.to_string()]);
    assert!(pages.iter().all(|page| page.layout[0].lane == 0));
}

#[test]
fn desktop_graph_does_not_reserve_a_lane_for_a_pin_outside_the_selected_history() {
    let fixture = Fixture::new();
    let commits = fixture.chain(3);
    assert_eq!(commits.len(), 3);
    let unrelated = fixture.commit(4, &[], "unrelated");
    fixture.tip("refs/heads/other", unrelated);
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: Some(GraphSeedFilter {
                    hidden_refs: Vec::new(),
                    solo_ref: Some("refs/heads/main".to_owned()),
                }),
                pinned_sha: Some(unrelated.to_string()),
                cursor: None,
                limit: 1,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(page.nodes.len(), 1);
    assert_eq!(page.nodes[0].sha, commits[2].to_string());
    assert_eq!(page.layout[0].lane, 0);
}

#[test]
fn desktop_graph_cursor_budget_includes_retained_references() {
    const REF_COUNT: usize = 20;
    const REF_NAME_PADDING: usize = 100;
    const PAGE_COUNT: usize = 6;
    const SESSION_BYTES: usize = 5_000;
    let fixture = Fixture::new();
    let commits = fixture.chain(PAGE_COUNT + 2);
    assert_eq!(commits.len(), PAGE_COUNT + 2);
    let tip = *commits.last().unwrap();
    for index in 0..REF_COUNT {
        fixture.tip(&format!("refs/heads/branch-{index}-{}", "x".repeat(REF_NAME_PADDING)), tip);
    }
    let limits = GraphPageLimits { max_session_bytes: SESSION_BYTES, ..test_limits() };
    let mut store = GraphPageStore::new(limits).unwrap();
    let mut cursor = None;
    let mut first_cursor = None;
    for index in 0..PAGE_COUNT {
        let page = store
            .desktop_graph_page(
                fixture.path(),
                &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor, limit: 1 },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(()),
            )
            .unwrap();
        assert_eq!(page.nodes.len(), 1);
        cursor = page.next_cursor;
        if index == 0 {
            first_cursor = cursor.clone();
        }
    }
    assert!(store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest {
                seed_filter: None,
                pinned_sha: None,
                cursor: first_cursor,
                limit: 1,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .is_err());
}

#[test]
fn desktop_graph_returns_an_empty_page_for_an_unborn_repository() {
    let fixture = Fixture::new();
    let mut store = GraphPageStore::new(test_limits()).unwrap();
    let page = store
        .desktop_graph_page(
            fixture.path(),
            &GraphPageRequest { seed_filter: None, pinned_sha: None, cursor: None, limit: 1 },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert!(page.nodes.is_empty());
    assert!(!page.has_more);
}

#[test]
fn stock_log_refuses_rendered_text_over_the_remote_response_budget() {
    const {
        assert!(
            OVERSIZED_LOG_COMMITS * OVERSIZED_LOG_MESSAGE_BYTES
                > shared_types::remote_protocol::MAX_RESPONSE_BYTES
        )
    };
    let fixture = Fixture::new();
    let message = "x".repeat(OVERSIZED_LOG_MESSAGE_BYTES);
    let mut parent = None;
    for index in 0..OVERSIZED_LOG_COMMITS {
        let parents: Vec<Oid> = parent.into_iter().collect();
        parent = Some(fixture.commit(index as i64, &parents, &message));
    }
    let tip = parent.unwrap();
    fixture.tip("refs/heads/main", tip);
    let commits = git_log_output(&fixture, &["--format=%H"], &LogCase::new(tip, &[], None, 0))
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(commits.len(), OVERSIZED_LOG_COMMITS);
    let result = render_stock_log(
        fixture.path(),
        StockLogOptions { graph: true, oneline: false, skip: 0, commits: &commits },
        &[tip.to_string()],
        &[],
        &LogFilter::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason.contains("response budget"))
    );
}

#[test]
fn stock_log_caps_stdout_before_the_child_finishes() {
    let source = include_str!("../src/graph_pages.rs");
    let rendering = source.split("pub fn render_stock_log(").nth(1).unwrap();
    let rendering = rendering.split("fn stop_git_log(").next().unwrap();
    assert!(!rendering.contains(".output()"));
    assert!(rendering.contains(".take((MAX_RENDERED_LOG_BYTES + 1) as u64)"));
    assert!(rendering.contains("stop_git_log(&mut self.child)"));
    assert!(rendering.contains("stream.stop()?;"));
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
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(session.node_count(), 2);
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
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
fn log_with_only_hidden_refs_does_not_walk_excluded_ancestry() {
    let fixture = Fixture::new();
    let commits = fixture.chain(NEGATIVE_ONLY_CHAIN_LENGTH);
    let population = fixture.session(test_limits()).node_count();
    assert_eq!(population, commits.len());
    assert!(population > NEGATIVE_ONLY_LOG_CHECKPOINTS);
    let hidden_tip = commits.last().unwrap();
    let filter = GraphSeedFilter { hidden_refs: vec![hidden_tip.to_string()], solo_ref: None };
    let mut checkpoints = 0;
    let session = GraphPageSession::capture_for_log(
        fixture.path(),
        test_limits(),
        1,
        Some(&filter),
        LogPageSelection { positive_refs: &[], filter: &LogFilter::default(), graph: false },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || {
            checkpoints += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(session.node_count(), 0);
    assert_eq!(session.snapshot().tips().len(), 0);
    assert_eq!(checkpoints, NEGATIVE_ONLY_LOG_CHECKPOINTS);
}

#[test]
fn log_order_does_not_seed_an_unused_frontier() {
    let source = include_str!("../src/graph_pages.rs");
    let capture = source.split("fn capture_filtered_pinned<F>(").nth(1).unwrap();
    let capture = capture.split("pub fn snapshot(&self)").next().unwrap();
    assert!(capture
        .contains("let mut frontier = if log_exclusions {\n            None\n        } else {"));
    assert_eq!(capture.matches("CommitFrontier::seeded(").count(), 1);
}

#[test]
fn log_with_only_hidden_refs_skips_the_repository_tip_budget() {
    let fixture = Fixture::new();
    let commits = fixture.chain(1);
    let tip = *commits.last().unwrap();
    for index in 0..GRAPH_SEED_TIP_BUDGET {
        fixture.tip(&format!("refs/heads/extra-{index}"), tip);
    }
    let reference_population = fixture
        .repo
        .references_glob("refs/heads/*")
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .len();
    assert_eq!(reference_population, GRAPH_SEED_TIP_BUDGET + 1);
    assert!(matches!(
        git_engine::capture_commit_graph_refs_filtered(fixture.path(), None),
        Err(Error::Validation { .. })
    ));

    let filter = GraphSeedFilter { hidden_refs: vec![tip.to_string()], solo_ref: None };
    let session = GraphPageSession::capture_for_log(
        fixture.path(),
        test_limits(),
        1,
        Some(&filter),
        LogPageSelection { positive_refs: &[], filter: &LogFilter::default(), graph: false },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(session.snapshot().tips().len(), 0);
    assert_eq!(session.node_count(), 0);

    let positive_refs = vec![tip.to_string()];
    let snapshot =
        git_engine::capture_commit_graph_refs_for_log(fixture.path(), &positive_refs, false)
            .unwrap();
    assert_eq!(snapshot.tips().len(), positive_refs.len());
}

#[test]
fn portable_log_cursor_binds_hidden_and_positive_selections() {
    let fixture = Fixture::new();
    let commits = fixture.chain(4);
    let population = fixture.session(test_limits()).node_count();
    assert!(population > 0);
    fixture.tip("refs/heads/old", commits[1]);
    fixture.tip("refs/heads/old-alias", commits[1]);
    let positive = vec![commits[3].to_string()];
    let filter =
        GraphSeedFilter { hidden_refs: vec!["refs/heads/old".to_string()], solo_ref: None };
    let limits = test_limits();
    let session = GraphPageSession::capture_for_log(
        fixture.path(),
        limits.clone(),
        1,
        Some(&filter),
        LogPageSelection { positive_refs: &positive, filter: &LogFilter::default(), graph: false },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(session.node_count(), 2);
    let mut first_store = GraphPageStore::new_portable(limits.clone()).unwrap();
    let cursor = first_store.insert(session, 1).unwrap().next_cursor.unwrap();
    let request = GraphPageRequest {
        seed_filter: Some(filter.clone()),
        pinned_sha: None,
        cursor: Some(cursor.clone()),
        limit: 1,
    };
    let mut fresh = GraphPageStore::new_portable(limits.clone()).unwrap();
    let resumed = fresh
        .log_page(
            fixture.path(),
            &request,
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert_eq!(resumed.nodes.len(), 1);
    assert_eq!(resumed.nodes[0].sha, commits[2].to_string());

    let alias_filter =
        GraphSeedFilter { hidden_refs: vec!["refs/heads/old-alias".to_string()], solo_ref: None };
    let mut fresh = GraphPageStore::new_portable(limits.clone()).unwrap();
    assert!(matches!(
        fresh.log_page(
            fixture.path(),
            &GraphPageRequest { seed_filter: Some(alias_filter), ..request.clone() },
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        ),
        Err(Error::GraphCursorRejected { .. })
    ));

    let redundant_positive = vec![commits[3].to_string(), commits[2].to_string()];
    let mut fresh = GraphPageStore::new_portable(limits).unwrap();
    assert!(matches!(
        fresh.log_page(
            fixture.path(),
            &request,
            &redundant_positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        ),
        Err(Error::GraphCursorRejected { .. })
    ));
}

#[test]
fn portable_cursor_rejects_a_recomputed_public_checksum() {
    let fixture = Fixture::new();
    let commits = fixture.chain(4);
    let limits = test_limits();
    let session = fixture.session(limits.clone());
    assert_eq!(session.node_count(), commits.len());
    let mut store = GraphPageStore::new_portable(limits).unwrap();
    let mut cursor = store.insert(session, 1).unwrap().next_cursor.unwrap();
    let forged_index = 2usize;
    let mut hasher = Sha256::new();
    for value in [
        b"gv-log-v3".as_slice(),
        cursor.snapshot_id.as_bytes(),
        &(forged_index as u64).to_be_bytes(),
    ] {
        hasher.update((value.len() as u64).to_be_bytes());
        hasher.update(value);
    }
    let checksum =
        hasher.finalize()[..8].iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    cursor.position = format!("{forged_index:016x}-{checksum}");
    let result = store.page(
        fixture.path(),
        &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: Some(cursor), limit: 1 },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::GraphCursorRejected { .. })));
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
    let limits = test_limits();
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
    assert!(matches!(
        store.page(other.path(), &request, git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::GraphCursorRejected { .. })
    ));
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
            git_engine::GitEnvironmentPolicy::ScrubInherited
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
            git_engine::GitEnvironmentPolicy::ScrubInherited
        ),
        Err(Error::GraphCursorRejected { .. })
    ));
    assert!(store
        .page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: Some(cursor),
                limit: 0
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err());
    store.insert(fixture.session(limits), 1).unwrap();
    assert!(matches!(
        store.page(fixture.path(), &request, git_engine::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::GraphCursorRejected { .. })
    ));
    let expired_limits = GraphPageLimits { max_age: Duration::ZERO, ..test_limits() };
    let mut expired = GraphPageStore::new(expired_limits.clone()).unwrap();
    let cursor = expired.insert(fixture.session(expired_limits), 1).unwrap().next_cursor;
    assert!(matches!(
        expired.page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor, limit: 1 },
            git_engine::GitEnvironmentPolicy::ScrubInherited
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
    assert_eq!(session.node_count(), 5);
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
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .unwrap();
    }
    assert_eq!(population, 5);
}

#[test]
fn opening_rails_shrink_a_wide_page_before_the_response_budget_is_exceeded() {
    let fixture = Fixture::new();
    for index in 0..WIDE_GRAPH_BRANCHES {
        let root = fixture.commit(index as i64, &[], "root");
        let tip = fixture.commit((WIDE_GRAPH_BRANCHES + index) as i64, &[root], "tip");
        fixture.tip(&format!("refs/heads/branch-{index:03}"), tip);
    }
    let reference_limits = test_limits();
    let mut reference_store = GraphPageStore::new(reference_limits.clone()).unwrap();
    let first =
        reference_store.insert(fixture.session(reference_limits), WIDE_GRAPH_PAGE_NODES).unwrap();
    assert_eq!(first.nodes.len(), WIDE_GRAPH_PAGE_NODES as usize);
    let second = reference_store
        .page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: first.next_cursor.clone(),
                limit: WIDE_GRAPH_PAGE_NODES,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert_eq!(second.nodes.len(), WIDE_GRAPH_PAGE_NODES as usize);
    assert_eq!(
        second.opening_rails.iter().filter(|rail| rail.is_some()).count(),
        first.nodes.len()
    );
    let estimated_size = |page: &GraphPage| {
        GRAPH_RESPONSE_ENVELOPE_BYTES
            + serde_json::to_vec(&page.nodes).unwrap().len()
            + serde_json::to_vec(&page.layout).unwrap().len()
            + serde_json::to_vec(&Vec::<Option<usize>>::new()).unwrap().len()
    };
    let budget = estimated_size(&first).max(estimated_size(&second));
    assert!(serde_json::to_vec(&first).unwrap().len() <= budget);
    assert!(serde_json::to_vec(&second).unwrap().len() > budget);
    let limits = GraphPageLimits { max_response_bytes: budget, ..test_limits() };
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let first = store.insert(fixture.session(limits), WIDE_GRAPH_PAGE_NODES).unwrap();
    assert_eq!(first.nodes.len(), WIDE_GRAPH_PAGE_NODES as usize);
    let second = store
        .page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: first.next_cursor,
                limit: WIDE_GRAPH_PAGE_NODES,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert!(!second.nodes.is_empty());
    assert!(second.nodes.len() < WIDE_GRAPH_PAGE_NODES as usize);
    assert!(second.next_cursor.is_some());
    assert!(matches!(second.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
    assert!(serde_json::to_vec(&second).unwrap().len() <= budget);
}

#[test]
fn oversized_node_reports_truncation_without_fabricating_a_commit() {
    let fixture = Fixture::new();
    let tip = fixture.commit(1, &[], &"x".repeat(2_000));
    fixture.tip("refs/heads/main", tip);
    let limits = GraphPageLimits { max_response_bytes: 1_500, ..test_limits() };
    let mut store = GraphPageStore::new(limits.clone()).unwrap();
    let page = store.insert(fixture.session(limits), 1).unwrap();
    assert!(page.nodes.is_empty());
    assert!(!page.has_more);
    assert!(matches!(page.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
}

#[test]
fn streamed_log_limits_retained_nodes_before_materializing_the_window() {
    let fixture = Fixture::new();
    let mut parent = None;
    for time in 0..12 {
        let parents: Vec<Oid> = parent.into_iter().collect();
        parent = Some(fixture.commit(time, &parents, &"x".repeat(2_000)));
    }
    let tip = parent.unwrap();
    fixture.tip("refs/heads/main", tip);
    let limits = GraphPageLimits { max_session_bytes: 5_000, ..test_limits() };
    let store = GraphPageStore::new_portable(limits).unwrap();
    let page = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 12 },
            &[tip.to_string()],
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert!(!page.nodes.is_empty());
    assert!(page.nodes.len() < 12);
    assert!(matches!(page.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
}

#[test]
fn streamed_log_oversized_first_commit_returns_an_empty_truncated_page() {
    let fixture = Fixture::new();
    let tip = fixture.commit(1, &[], &"x".repeat(2_000));
    fixture.tip("refs/heads/main", tip);
    let limits = GraphPageLimits { max_response_bytes: 1_500, ..test_limits() };
    let store = GraphPageStore::new_portable(limits).unwrap();
    let page = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 1 },
            &[tip.to_string()],
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert!(page.nodes.is_empty());
    assert!(!page.has_more);
    assert!(page.next_cursor.is_none());
    assert!(matches!(page.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
}

#[test]
fn streamed_log_layout_continues_rows_and_edges_across_pages() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let tip = fixture.commit(2, &[root], "tip");
    fixture.tip("refs/heads/main", tip);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 1 },
            &[tip.to_string()],
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(first.nodes.len(), 1);
    assert_eq!(first.layout[0].row, 0);
    assert_eq!(first.layout[0].edges.len(), 1);
    assert_eq!(first.layout[0].edges[0].parent_sha, root.to_string());
    assert_eq!(first.layout[0].edges[0].parent_row, 1);
    let second = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: first.next_cursor,
                limit: 1,
            },
            &[tip.to_string()],
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(second.nodes.len(), 1);
    assert_eq!(second.layout[0].row, 1);
    assert_eq!(second.layout[0].lane, first.layout[0].edges[0].parent_lane);
    assert_eq!(second.opening_rails[second.layout[0].lane], Some(1));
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
                .streamed_log_page(
                    fixture.path(),
                    &request,
                    &case.positive,
                    &case.filter,
                    graph,
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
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
                git_engine::GitEnvironmentPolicy::ScrubInherited,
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
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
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
                git_engine::render_graph_page(
                    fixture.path(),
                    cursor.as_ref(),
                    &page,
                    oneline,
                    &case.hidden,
                    &case.filter,
                    test_limits()
                        .parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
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
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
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
fn paged_log_of_an_unmatched_merge_equals_the_unpaged_log() {
    let fixture = Fixture::new();
    let root = fixture.commit_as(1, &[], "root", "Bob");
    let left = fixture.commit_as(2, &[root], "left", "Alice");
    let right = fixture.commit_as(3, &[root], "right", "Alice");
    let merge = fixture.commit_as(4, &[left, right], "merge", "Bob");
    fixture.tip("refs/heads/main", merge);
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(merge, &[], Some("Alice"), 2));
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(merge, &[], None, 4));
}

#[test]
fn paged_log_of_a_newer_shared_ancestor_equals_the_unpaged_log() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let shared = fixture.commit(40, &[root], "shared");
    let older_child = fixture.commit(2, &[shared], "older child");
    let newer_child = fixture.commit(50, &[shared], "newer child");
    let merge = fixture.commit(60, &[newer_child, older_child], "merge");
    fixture.tip("refs/heads/main", merge);
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(merge, &[], None, 5));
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
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[], Some("Alice"), 7));
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[], None, 11));
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[b1], Some("Alice"), 6));
    assert_paged_log_matches_unpaged(&fixture, &LogCase::new(tip, &[b1], None, 9));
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
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let rest = render_stock_log(
        fixture.path(),
        StockLogOptions { graph: true, oneline: false, skip: 1, commits: &tail },
        &positive,
        &[],
        &LogFilter::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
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
fn streamed_log_cursor_rejects_a_tampered_position() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let tip = fixture.commit(2, &[root], "tip");
    fixture.tip("refs/heads/main", tip);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = vec![tip.to_string()];
    let first = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 1 },
            &positive,
            &LogFilter::default(),
            true,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    let mut cursor = first.next_cursor.unwrap();
    cursor.position.replace_range(..1, "1");
    let error = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: Some(cursor),
                limit: 1,
            },
            &positive,
            &LogFilter::default(),
            true,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap_err();
    assert!(matches!(error, Error::GraphCursorRejected { .. }));
}

#[test]
fn streamed_log_cursor_rejects_a_recomputed_public_checksum() {
    let fixture = Fixture::new();
    let commits = fixture.chain(4);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = vec![commits[3].to_string()];
    let first = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 1 },
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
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
    let result = store.streamed_log_page(
        fixture.path(),
        &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: Some(cursor), limit: 1 },
        &positive,
        &LogFilter::default(),
        false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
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

fn frontier_queue(cursor: &GraphCursor) -> Vec<String> {
    let state = cursor_state(cursor);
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
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor, limit },
            positive,
            filter,
            graph,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap()
}

fn assert_streamed_graph_text_matches_stock_git(
    store: &GraphPageStore,
    fixture: &Fixture,
    positive: &[String],
    filter: &LogFilter,
    limit: u32,
) -> Vec<GraphPage> {
    let case = LogCase {
        positive: positive.to_vec(),
        hidden: Vec::new(),
        filter: filter.clone(),
        commits: 0,
    };
    let path = std::env::var_os("PATH").unwrap();
    let system_git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let stock = |flags: &[&str]| {
        let mut command = Command::new(&system_git);
        for name in STOCK_LOG_SCRUBBED_ENVIRONMENT {
            command.env_remove(name);
        }
        let output = command
            .arg("-C")
            .arg(fixture.path())
            .arg("log")
            .args(flags)
            .args(case.selection())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let expected_shas =
        stock(&["--topo-order", "--format=%H"]).lines().map(str::to_owned).collect::<Vec<_>>();
    assert!(expected_shas.len() > 1);
    let flags = ["--graph", "--oneline", "--no-decorate", "--topo-order"];
    let expected_text = stock(&flags);
    assert!(!expected_text.is_empty());
    let mut pages = Vec::new();
    let mut cursor = None;
    let mut shas = Vec::new();
    let mut text = String::new();
    let mut previous_stock = String::new();
    loop {
        let page = streamed_page(store, fixture, positive, filter, true, cursor.clone(), limit);
        assert!(!page.nodes.is_empty());
        assert!(page.nodes.len() <= limit as usize);
        assert_eq!(page.has_more, page.next_cursor.is_some());
        assert!(page.truncation.is_none());
        shas.extend(page_shas(&page));
        assert!(shas.len() <= expected_shas.len());
        assert_eq!(shas, expected_shas[..shas.len()]);
        let rendered = git_engine::render_graph_page(
            fixture.path(),
            cursor.as_ref(),
            &page,
            true,
            &case.hidden,
            filter,
            test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
        )
        .unwrap();
        let max_count = format!("--max-count={}", shas.len());
        let mut page_flags = flags.to_vec();
        page_flags.push(&max_count);
        let current_stock = stock(&page_flags);
        let expected_page = current_stock.strip_prefix(&previous_stock).unwrap();
        assert_eq!(rendered, expected_page, "page={} limit={limit}", pages.len());
        text.push_str(&rendered);
        assert_eq!(text, current_stock);
        previous_stock = current_stock;
        cursor = page.next_cursor.clone();
        pages.push(page);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(shas, expected_shas);
    assert_eq!(text, expected_text);
    if pages.len() == 1 {
        let split_limit = u32::try_from(shas.len().div_ceil(2)).unwrap();
        let split = assert_streamed_graph_text_matches_stock_git(
            store,
            fixture,
            positive,
            filter,
            split_limit,
        );
        assert!(split.len() > 1);
    }
    pages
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
fn streamed_linear_cursor_carries_the_walk_frontier_instead_of_an_anchor() {
    let fixture = Fixture::new();
    let commits = fixture.chain(4);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = vec![commits[3].to_string()];
    let first = streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, None, 1);
    let cursor = first.next_cursor.unwrap();
    assert_eq!(frontier_queue(&cursor), vec![commits[2].to_string()]);
    let second =
        streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, Some(cursor), 1);
    assert_eq!(page_shas(&second), vec![commits[2].to_string()]);
}

#[test]
fn equal_dated_ancestor_and_descendant_tips_match_stock_git_on_every_page() {
    const PAGE_LIMIT: u32 = 1;
    const EXPECTED_COMMITS: usize = 4;
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let ancestor = fixture.commit(3, &[root], "ancestor");
    let descendant = fixture.commit(3, &[ancestor], "descendant");
    let side = fixture.commit(2, &[root], "side");
    fixture.tip("refs/heads/ancestor", ancestor);
    fixture.tip("refs/heads/descendant", descendant);
    fixture.tip("refs/heads/side", side);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    for tips in [[ancestor, descendant, side], [descendant, ancestor, side]] {
        let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
        let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
        assert_eq!(expected.len(), EXPECTED_COMMITS);
        let mut actual = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = None;
        loop {
            let page = streamed_page(
                &store,
                &fixture,
                &positive,
                &LogFilter::default(),
                false,
                cursor,
                PAGE_LIMIT,
            );
            assert!(!page.nodes.is_empty());
            for sha in page_shas(&page) {
                assert!(seen.insert(sha.clone()), "repeated commit {sha}");
                actual.push(sha);
            }
            assert_eq!(actual, expected[..actual.len()]);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(actual, expected);
    }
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
        assert_eq!(frontier_queue(&cursor), vec![commits[last - 1].to_string()]);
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
                assert_eq!(frontier_queue(following), vec![commits[head - 1].to_string()]);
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
fn deep_multi_tip_log_page_resumes_from_both_frontier_lanes() {
    const BASE_LENGTH: usize = 4;
    const LANE_LENGTH: usize = 5;
    const PAGE_LENGTH: u32 = 3;
    let fixture = Fixture::new();
    let base = fixture.chain(BASE_LENGTH);
    let mut left = vec![*base.last().unwrap()];
    let mut right = vec![*base.last().unwrap()];
    for index in 0..LANE_LENGTH {
        let time = 10 + 2 * index as i64;
        left.push(fixture.commit(time, &[*left.last().unwrap()], "left"));
        right.push(fixture.commit(time + 1, &[*right.last().unwrap()], "right"));
    }
    let left_tip = *left.last().unwrap();
    let right_tip = *right.last().unwrap();
    fixture.tip("refs/heads/left", left_tip);
    fixture.tip("refs/heads/right", right_tip);
    let positive = vec![left_tip.to_string(), right_tip.to_string()];
    let filter = LogFilter::default();
    let expected = expected_log(&fixture, &positive, &filter, false);
    assert_eq!(expected.len(), BASE_LENGTH + 2 * LANE_LENGTH);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = streamed_page(&store, &fixture, &positive, &filter, false, None, PAGE_LENGTH);
    assert_eq!(
        page_shas(&first),
        [right_tip, left_tip, right[LANE_LENGTH - 1]].map(|oid| oid.to_string())
    );
    let cursor = first.next_cursor.clone().unwrap();
    let mut queue = frontier_queue(&cursor);
    queue.sort();
    let mut expected_queue =
        vec![left[LANE_LENGTH - 1].to_string(), right[LANE_LENGTH - 2].to_string()];
    expected_queue.sort();
    assert_eq!(queue, expected_queue);
    remove_loose_commit(&fixture, right[LANE_LENGTH - 1]);
    let second =
        streamed_page(&store, &fixture, &positive, &filter, false, Some(cursor), PAGE_LENGTH);
    assert_eq!(page_shas(&second), expected[PAGE_LENGTH as usize..2 * PAGE_LENGTH as usize]);
    let rest =
        collect_streamed(&store, &fixture, &positive, second.next_cursor.clone(), PAGE_LENGTH);
    let mut shas = page_shas(&first);
    shas.extend(page_shas(&second));
    shas.extend(rest);
    assert_eq!(shas, expected);
}

#[test]
fn multi_lane_topo_cursor_resumes_after_the_emitted_tip_is_removed() {
    const PAGE_LENGTH: u32 = 1;
    const EXPECTED_COMMITS: usize = 5;
    const EXPECTED_FRONTIER: usize = 2;
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let left_parent = fixture.commit(18, &[root], "left parent");
    let right_parent = fixture.commit(17, &[root], "right parent");
    let left = fixture.commit(20, &[left_parent], "left");
    let right = fixture.commit(19, &[right_parent], "right");
    fixture.tip("refs/heads/left", left);
    fixture.tip("refs/heads/right", right);
    let positive = vec![left.to_string(), right.to_string()];
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), true);
    assert_eq!(expected.len(), EXPECTED_COMMITS);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first =
        streamed_page(&store, &fixture, &positive, &LogFilter::default(), true, None, PAGE_LENGTH);
    assert_eq!(page_shas(&first), expected[..PAGE_LENGTH as usize]);
    let cursor = first.next_cursor.unwrap();
    assert_eq!(frontier_queue(&cursor).len(), EXPECTED_FRONTIER);
    remove_loose_commit(&fixture, left);
    let second = streamed_page(
        &store,
        &fixture,
        &positive,
        &LogFilter::default(),
        true,
        Some(cursor),
        PAGE_LENGTH,
    );
    assert_eq!(page_shas(&second), expected[1..2]);
}

#[test]
fn cursor_preserves_a_frontier_larger_than_the_old_limit() {
    const TIP_COUNT: usize = 1026;
    const EXPECTED_FRONTIER: usize = TIP_COUNT - 1;
    let fixture = Fixture::new();
    let positive = (0..TIP_COUNT)
        .map(|index| {
            let oid = fixture.commit(index as i64, &[], "independent");
            fixture.tip(&format!("refs/heads/tip-{index}"), oid);
            oid.to_string()
        })
        .collect::<Vec<_>>();
    assert_eq!(positive.len(), TIP_COUNT);
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected.len(), TIP_COUNT);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, None, 1);
    assert_eq!(page_shas(&first), expected[..1]);
    let cursor = first.next_cursor.unwrap();
    assert_eq!(frontier_queue(&cursor).len(), EXPECTED_FRONTIER);
    assert!(cursor_state(&cursor)["walk"].get("dated").is_some());
    remove_loose_commit(&fixture, Oid::from_str(&expected[0]).unwrap());
    let second =
        streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, Some(cursor), 1);
    assert_eq!(page_shas(&second), expected[1..2]);
}

#[test]
fn streamed_topo_cursor_with_near_cap_negative_refs_matches_stock_git() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let middle = fixture.commit(2, &[root], "middle");
    let tip = fixture.commit(3, &[middle], "tip");
    fixture.tip("refs/heads/main", tip);
    let component = "h".repeat(HIDDEN_REF_COMPONENT_BYTES);
    let hidden_ref = format!("refs/heads/{component}/{component}");
    fixture.tip(&hidden_ref, root);
    let case = LogCase {
        positive: vec![tip.to_string()],
        hidden: vec![hidden_ref.clone(); NEAR_CAP_HIDDEN_REFS],
        filter: LogFilter::default(),
        commits: 2,
    };
    assert_eq!(case.hidden.len(), NEAR_CAP_HIDDEN_REFS);
    assert!(case.hidden.iter().map(String::len).sum::<usize>() > 4 * CURSOR_INPUT_BOUND);
    let stock = LogCase {
        positive: case.positive.clone(),
        hidden: vec![hidden_ref],
        filter: case.filter.clone(),
        commits: case.commits,
    };
    let expected = git_log_output(&fixture, &["--format=%H", "--topo-order"], &stock)
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(expected, vec![tip.to_string(), middle.to_string()]);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = case_page(&store, &fixture, &case, true, None, 1).unwrap();
    assert_eq!(page_shas(&first), expected[..1]);
    let second = case_page(&store, &fixture, &case, true, first.next_cursor, 1).unwrap();
    assert_eq!(page_shas(&second), expected[1..]);
    assert!(!second.has_more);
}

#[test]
fn full_dated_page_with_a_wide_frontier_uses_one_bounded_reachability_walk() {
    let source = include_str!("../src/graph_pages.rs");
    let reachability = source.split("fn frontier_reachable<").nth(1).unwrap();
    let reachability = reachability.split("fn advance_dated<").next().unwrap();
    assert_eq!(reachability.matches(".revwalk()").count(), SINGLE_REACHABILITY_WALK);
    assert!(reachability.contains("checkpoint()?"));
    assert!(reachability.contains("index >= MAX_NODES"));
    let resume = source.split("fn resume<F>(self, repo: &Repository").nth(1).unwrap();
    let resume = resume.split("fn frontier_reachable<").next().unwrap();
    assert!(!resume.contains("graph_descendant_of"));

    let fixture = Fixture::new();
    let tip_count = FULL_WIDE_PAGE as usize + FULL_WIDE_FRONTIER;
    let positive = (0..tip_count)
        .map(|index| fixture.commit(index as i64, &[], "independent").to_string())
        .collect::<Vec<_>>();
    assert_eq!(positive.len(), tip_count);
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected.len(), tip_count);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = streamed_page(
        &store,
        &fixture,
        &positive,
        &LogFilter::default(),
        false,
        None,
        FULL_WIDE_PAGE,
    );
    assert_eq!(first.nodes.len(), FULL_WIDE_PAGE as usize);
    assert_eq!(page_shas(&first), expected[..FULL_WIDE_PAGE as usize]);
    let cursor = first.next_cursor.unwrap();
    assert_eq!(frontier_queue(&cursor).len(), FULL_WIDE_FRONTIER);
    assert!(cursor_state(&cursor)["walk"].get("dated").is_some());
}

#[test]
fn wide_dated_frontier_does_not_rescan_an_unrelated_deep_chain() {
    let fixture = Fixture::new();
    let mut chain = Vec::with_capacity(ROOT_BOUND_CHAIN);
    for index in 0..ROOT_BOUND_CHAIN {
        let parents: Vec<Oid> = chain.last().copied().into_iter().collect();
        chain.push(fixture.commit(index as i64, &parents, "chain"));
    }
    assert_eq!(chain.len(), ROOT_BOUND_CHAIN);
    let mut positive = (0..ROOT_BOUND_TIPS)
        .map(|index| {
            let root = fixture.commit(index as i64, &[], &format!("root {index}"));
            fixture.commit((ROOT_BOUND_CHAIN + index) as i64, &[root], "independent").to_string()
        })
        .collect::<Vec<_>>();
    positive.push(chain[ROOT_BOUND_CHAIN - 1].to_string());
    assert_eq!(positive.len(), ROOT_BOUND_TIPS + 1);
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected.len(), 2 * ROOT_BOUND_TIPS + ROOT_BOUND_CHAIN);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut cursor = None;
    let mut actual = Vec::new();
    for page_index in 0..3 {
        let mut walk_steps = 0;
        let page = store
            .streamed_log_page(
                fixture.path(),
                &GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: None,
                    cursor,
                    limit: ROOT_BOUND_PAGE,
                },
                &positive,
                &LogFilter::default(),
                false,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || {
                    walk_steps += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(page.nodes.len(), ROOT_BOUND_PAGE as usize);
        assert!(page.has_more);
        cursor = page.next_cursor.clone();
        let next = cursor.as_ref().unwrap();
        assert!(next.position.len() < CURSOR_INPUT_BOUND);
        assert!(cursor_state(next)["walk"].get("dated").is_some());
        if page_index == 0 {
            assert!(walk_steps >= ROOT_BOUND_CHAIN);
        } else {
            assert!(
                walk_steps <= MAX_RESUMED_ROOT_CHECKPOINTS,
                "page {page_index} visited {walk_steps} commits"
            );
        }
        actual.extend(page_shas(&page));
    }
    let remaining = collect_streamed(&store, &fixture, &positive, cursor, FULL_WIDE_PAGE);
    actual.extend(remaining);
    assert_eq!(actual, expected);
}

#[test]
fn resumed_merge_keeps_each_parent_lane_root_separate() {
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let mut chain = Vec::with_capacity(ROOT_BOUND_CHAIN);
    for index in 0..ROOT_BOUND_CHAIN {
        let parents: Vec<Oid> = chain.last().copied().into_iter().collect();
        chain.push(fixture.commit(index as i64, &parents, "deep"));
    }
    let deep = chain[ROOT_BOUND_CHAIN - 1];
    let independent = fixture.commit(ROOT_BOUND_CHAIN as i64 + 2, &[], "independent");
    let merge = fixture.commit(ROOT_BOUND_CHAIN as i64 + 3, &[deep, independent], "merge");
    let tip = fixture.commit(ROOT_BOUND_CHAIN as i64 + 4, &[merge], "tip");
    let first_root = fixture.commit(ROOT_BOUND_CHAIN as i64 + 5, &[], "first root");
    let positive = vec![tip.to_string(), first_root.to_string()];
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected[..4], [first_root, tip, merge, independent].map(|oid| oid.to_string()));
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut cursor = None;
    for oid in [first_root, tip, merge] {
        let mut walk_steps = 0;
        let page = store
            .streamed_log_page(
                fixture.path(),
                &GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: None,
                    cursor,
                    limit: PAGE_LENGTH,
                },
                &positive,
                &LogFilter::default(),
                false,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || {
                    walk_steps += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(page_shas(&page), vec![oid.to_string()]);
        if oid == merge {
            assert!(walk_steps <= MAX_RESUMED_ROOT_CHECKPOINTS);
        }
        cursor = page.next_cursor;
        assert!(cursor_state(cursor.as_ref().unwrap())["walk"].get("dated").is_some());
    }
    let roots = cursor_state(cursor.as_ref().unwrap())["walk"]["dated"]["roots"]
        .as_array()
        .unwrap()
        .clone();
    let deep_roots =
        roots.iter().find(|entry| entry[0] == deep.to_string()).unwrap()[1].as_array().unwrap();
    assert_eq!(deep_roots, &vec![serde_json::Value::String(chain[0].to_string())]);
    let mut walk_steps = 0;
    let page = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: None, seed_filter: None, cursor, limit: PAGE_LENGTH },
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || {
                walk_steps += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(page_shas(&page), vec![independent.to_string()]);
    assert!(walk_steps <= MAX_RESUMED_ROOT_CHECKPOINTS);
    assert!(cursor_state(page.next_cursor.as_ref().unwrap())["walk"].get("dated").is_some());
}

#[test]
fn deep_merge_chain_keeps_one_commit_pages_resumable() {
    const MERGE_COUNT: usize = 220;
    const MERGE_PARENT_COUNT: usize = 2;
    const PAGE_COUNT: usize = 16;
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let mut tip = fixture.commit(0, &[], "base");
    for index in 0..MERGE_COUNT {
        let side = fixture.commit((2 * index + 1) as i64, &[], "side");
        tip = fixture.commit((2 * index + 2) as i64, &[tip, side], "merge");
    }
    let first = fixture.commit((2 * MERGE_COUNT + 1) as i64, &[], "first");
    let positive = vec![tip.to_string(), first.to_string()];
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected.len(), 2 * MERGE_COUNT + 2);
    assert_eq!(expected[0], first.to_string());
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut cursor = None;
    for index in 0..PAGE_COUNT {
        let page = streamed_page(
            &store,
            &fixture,
            &positive,
            &LogFilter::default(),
            false,
            cursor,
            PAGE_LENGTH,
        );
        assert_eq!(page_shas(&page), expected[index..index + PAGE_LENGTH as usize]);
        let next = page.next_cursor.as_ref().unwrap();
        let state = cursor_state(next);
        let dated = state["walk"]["dated"].as_object().unwrap();
        let frontier = dated["queue"].as_array().unwrap();
        let roots = dated["roots"].as_array().unwrap();
        assert!(!frontier.is_empty());
        assert!(roots.len() <= frontier.len() * (MERGE_PARENT_COUNT + 1));
        cursor = page.next_cursor;
    }
}

#[test]
fn root_walk_over_the_commit_budget_uses_replay() {
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let mut parent = None;
    for index in 0..OVER_BUDGET_CHAIN {
        let parents: Vec<Oid> = parent.into_iter().collect();
        parent = Some(fixture.commit(index as i64, &parents, "chain"));
    }
    let tip = parent.unwrap();
    let unrelated = fixture.commit(OVER_BUDGET_CHAIN as i64, &[], "unrelated");
    let positive = vec![tip.to_string(), unrelated.to_string()];
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut walk_steps = 0;
    let first = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: None,
                limit: PAGE_LENGTH,
            },
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || {
                walk_steps += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(page_shas(&first), vec![unrelated.to_string()]);
    assert!(first.has_more);
    let cursor = first.next_cursor.unwrap();
    assert!(walk_steps >= ROOT_WALK_BUDGET);
    assert_eq!(cursor_state(&cursor)["walk"], "replay");
    let second = streamed_page(
        &store,
        &fixture,
        &positive,
        &LogFilter::default(),
        false,
        Some(cursor),
        PAGE_LENGTH,
    );
    assert_eq!(page_shas(&second).len(), PAGE_LENGTH as usize);
}

#[test]
fn root_walk_shares_a_deep_ancestor_across_frontier_tips() {
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let mut parent = None;
    for index in 0..SHARED_ROOT_CHAIN {
        let parents: Vec<Oid> = parent.into_iter().collect();
        parent = Some(fixture.commit(index as i64, &parents, "chain"));
    }
    let ancestor = parent.unwrap();
    let mut positive = (0..SHARED_ROOT_TIPS)
        .map(|index| {
            fixture.commit((SHARED_ROOT_CHAIN + index) as i64, &[ancestor], "tip").to_string()
        })
        .collect::<Vec<_>>();
    let unrelated = fixture.commit((SHARED_ROOT_CHAIN + SHARED_ROOT_TIPS) as i64, &[], "unrelated");
    positive.push(unrelated.to_string());
    assert_eq!(positive.len(), SHARED_ROOT_TIPS + 1);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut walk_steps = 0;
    let first = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: None,
                limit: PAGE_LENGTH,
            },
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || {
                walk_steps += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(first.nodes.len(), PAGE_LENGTH as usize);
    assert_eq!(page_shas(&first), vec![unrelated.to_string()]);
    assert!(first.has_more);
    let cursor = first.next_cursor.as_ref().unwrap();
    assert_eq!(frontier_queue(cursor).len(), SHARED_ROOT_TIPS);
    assert!(cursor_state(cursor)["walk"].get("dated").is_some());
    assert!(walk_steps >= SHARED_ROOT_CHAIN);
    assert!(walk_steps <= MAX_SHARED_ROOT_STEPS);
}

#[test]
fn rooted_walk_at_the_frontier_tip_limit_stays_resumable() {
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let positive = (0..FULL_ROOTED_FRONTIER_TIPS)
        .map(|index| fixture.commit(index as i64, &[], "independent").to_string())
        .collect::<Vec<_>>();
    assert_eq!(positive.len(), FULL_ROOTED_FRONTIER_TIPS);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first =
        streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, None, PAGE_LENGTH);
    assert_eq!(first.nodes.len(), PAGE_LENGTH as usize);
    assert!(first.has_more);
    let cursor = first.next_cursor.unwrap();
    assert_eq!(frontier_queue(&cursor).len(), MAX_DATED_FRONTIER_TIPS);
    assert!(cursor_state(&cursor)["walk"].get("dated").is_some());
    let second = streamed_page(
        &store,
        &fixture,
        &positive,
        &LogFilter::default(),
        false,
        Some(cursor),
        PAGE_LENGTH,
    );
    assert_eq!(second.nodes.len(), PAGE_LENGTH as usize);
}

#[test]
fn rooted_walk_replays_before_its_encoded_cursor_exceeds_the_input_bound() {
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let positive = (0..ENCODED_ROOTED_FRONTIER_TIPS)
        .map(|index| {
            let root = fixture.commit(index as i64, &[], &format!("root {index}"));
            fixture
                .commit((ENCODED_ROOTED_FRONTIER_TIPS + index) as i64, &[root], "tip")
                .to_string()
        })
        .chain(std::iter::once(
            fixture.commit((2 * ENCODED_ROOTED_FRONTIER_TIPS) as i64, &[], "first").to_string(),
        ))
        .collect::<Vec<_>>();
    assert_eq!(positive.len(), ENCODED_ROOTED_FRONTIER_TIPS + 1);
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected.len(), 2 * ENCODED_ROOTED_FRONTIER_TIPS + 1);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut walk_steps = 0;
    let first = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: None,
                cursor: None,
                limit: PAGE_LENGTH,
            },
            &positive,
            &LogFilter::default(),
            false,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || {
                walk_steps += 1;
                Ok(())
            },
        )
        .unwrap();
    assert!(walk_steps <= MAX_ENCODED_ROOT_WALK_STEPS, "visited {walk_steps} commits");
    assert_eq!(page_shas(&first), expected[..PAGE_LENGTH as usize]);
    let cursor = first.next_cursor.as_ref().unwrap();
    assert!(cursor.position.len() <= CURSOR_INPUT_BOUND);
    assert_eq!(cursor_state(cursor)["walk"], "replay");
    let second = streamed_page(
        &store,
        &fixture,
        &positive,
        &LogFilter::default(),
        false,
        first.next_cursor,
        PAGE_LENGTH,
    );
    assert_eq!(page_shas(&second), expected[PAGE_LENGTH as usize..2 * PAGE_LENGTH as usize]);
}

#[test]
fn rooted_walk_replays_before_its_page_exceeds_the_response_bound() {
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let first_message = "m".repeat(RESPONSE_BOUND_FIRST_MESSAGE_BYTES);
    let positive = (0..RESPONSE_BOUND_ROOTED_FRONTIER_TIPS)
        .map(|index| {
            let root = fixture.commit(index as i64, &[], &format!("root {index}"));
            fixture
                .commit((RESPONSE_BOUND_ROOTED_FRONTIER_TIPS + index) as i64, &[root], "tip")
                .to_string()
        })
        .chain(std::iter::once(
            fixture
                .commit((2 * RESPONSE_BOUND_ROOTED_FRONTIER_TIPS) as i64, &[], &first_message)
                .to_string(),
        ))
        .collect::<Vec<_>>();
    assert_eq!(positive.len(), RESPONSE_BOUND_ROOTED_FRONTIER_TIPS + 1);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first =
        streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, None, PAGE_LENGTH);
    assert_eq!(first.nodes.len(), PAGE_LENGTH as usize);
    assert_eq!(first.nodes[0].summary.len(), RESPONSE_BOUND_FIRST_MESSAGE_BYTES);
    let cursor = first.next_cursor.as_ref().unwrap();
    assert!(cursor.position.len() <= CURSOR_INPUT_BOUND);
    assert!(serde_json::to_vec(&first).unwrap().len() <= CURSOR_INPUT_BOUND);
    assert_eq!(cursor_state(cursor)["walk"], "replay");
    let second = streamed_page(
        &store,
        &fixture,
        &positive,
        &LogFilter::default(),
        false,
        first.next_cursor,
        PAGE_LENGTH,
    );
    assert_eq!(second.nodes.len(), PAGE_LENGTH as usize);
}

#[test]
fn day_scale_clock_skew_keeps_a_previously_emitted_ancestor() {
    const EXPECTED_COMMITS: usize = 3;
    const PAGE_LENGTH: u32 = 1;
    let fixture = Fixture::new();
    let ancestor = fixture.commit(3 * DAY, &[], "ancestor");
    let child = fixture.commit(DAY, &[ancestor], "child");
    let tip = fixture.commit(2 * DAY, &[child], "tip");
    let positive = vec![ancestor.to_string(), tip.to_string()];
    let expected = expected_log(&fixture, &positive, &LogFilter::default(), false);
    assert_eq!(expected.len(), EXPECTED_COMMITS);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first =
        streamed_page(&store, &fixture, &positive, &LogFilter::default(), false, None, PAGE_LENGTH);
    assert_eq!(page_shas(&first), vec![ancestor.to_string()]);
    let mut actual = page_shas(&first);
    actual.extend(collect_streamed(&store, &fixture, &positive, first.next_cursor, PAGE_LENGTH));
    assert_eq!(actual, expected);
    assert_eq!(actual.iter().collect::<HashSet<_>>().len(), EXPECTED_COMMITS);
}

#[test]
fn topo_frontier_over_the_old_budget_resumes_to_completion() {
    const TIP_COUNT: usize = 1_026;
    let fixture = Fixture::new();
    let positive = (0..TIP_COUNT)
        .map(|index| fixture.commit(index as i64, &[], "independent").to_string())
        .collect::<Vec<_>>();
    assert_eq!(positive.len(), TIP_COUNT);
    let case =
        LogCase { positive, hidden: Vec::new(), filter: LogFilter::default(), commits: TIP_COUNT };
    let expected: Vec<String> = git_log_output(&fixture, &["--format=%H", "--topo-order"], &case)
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(expected.len(), TIP_COUNT);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = case_page(&store, &fixture, &case, true, None, 1).unwrap();
    let cursor = first.next_cursor.as_ref().unwrap();
    assert!(cursor.position.len() < CURSOR_INPUT_BOUND);
    assert!(cursor_state(cursor)["walk"].get("topo").is_some());
    let mut actual = page_shas(&first);
    actual.extend(collect_filtered_from_cursor(
        &store,
        &fixture,
        &case,
        true,
        first.next_cursor,
        256,
    ));
    assert_eq!(actual, expected);
}

fn collect_streamed(
    store: &GraphPageStore,
    fixture: &Fixture,
    positive: &[String],
    mut cursor: Option<GraphCursor>,
    limit: u32,
) -> Vec<String> {
    let mut shas = Vec::new();
    while let Some(next) = cursor {
        let page = streamed_page(
            store,
            fixture,
            positive,
            &LogFilter::default(),
            false,
            Some(next),
            limit,
        );
        assert!(!page.nodes.is_empty());
        shas.extend(page_shas(&page));
        cursor = page.next_cursor;
    }
    shas
}

#[test]
fn paged_multi_tip_log_with_ties_skew_and_a_right_lane_row_equals_the_unpaged_log() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(1, &[], "base", "Bob");
    let skewed = fixture.commit_as(0, &[base], "x", "Alice");
    let a1 = fixture.commit_as(2, &[base], "a1", "Alice");
    let b1 = fixture.commit_as(3, &[skewed], "b1", "Bob");
    let b2 = fixture.commit_as(4, &[b1], "b2", "Alice");
    let merge = fixture.commit_as(6, &[a1, b2], "m", "Bob");
    let tied = fixture.commit_as(6, &[base], "t1", "Alice");
    fixture.tip("refs/heads/main", merge);
    fixture.tip("refs/heads/tied", tied);
    let graph = git_log_output(
        &fixture,
        &["--graph", "--oneline", "--no-decorate"],
        &LogCase::tips(&[merge, tied], &[], None, 7),
    );
    assert!(graph.lines().any(|line| line.starts_with("* | ")));
    assert_paged_log_matches_unpaged(&fixture, &LogCase::tips(&[merge, tied], &[], None, 7));
    assert_paged_log_matches_unpaged(
        &fixture,
        &LogCase::tips(&[merge, tied], &[], Some("Alice"), 4),
    );
    assert_paged_log_matches_unpaged(&fixture, &LogCase::tips(&[merge, tied], &[skewed], None, 5));
    assert_paged_log_matches_unpaged(
        &fixture,
        &LogCase::tips(&[merge, tied], &[skewed], Some("Alice"), 3),
    );
}

#[test]
fn pinned_layout_is_retained_across_pages_and_rejects_a_different_pin() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let pinned_tip = fixture.commit(2, &[root], "pinned");
    let first_tip = fixture.commit(3, &[root], "first");
    fixture.tip("refs/heads/first", first_tip);
    fixture.tip("refs/heads/pinned", pinned_tip);
    let pinned = pinned_tip.to_string();
    let limits = test_limits();
    let session = GraphPageSession::capture_for_page_pinned(
        fixture.path(),
        limits.clone(),
        1,
        None,
        Some(&pinned),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .unwrap();
    let mut store = GraphPageStore::new(limits).unwrap();
    let first = store.insert(session, 1).unwrap();
    assert!(!first.nodes.is_empty());
    assert_eq!(first.nodes[0].sha, first_tip.to_string());
    assert_ne!(first.layout[0].lane, 0);
    assert_eq!(first.layout.len(), first.nodes.len());
    let cursor = first.next_cursor.unwrap();
    let wrong = GraphPageRequest {
        pinned_sha: None,
        seed_filter: None,
        cursor: Some(cursor.clone()),
        limit: 1,
    };
    assert!(store
        .page(fixture.path(), &wrong, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .is_err());
    let next = store
        .page(
            fixture.path(),
            &GraphPageRequest { pinned_sha: Some(pinned.clone()), ..wrong },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert!(!next.nodes.is_empty());
    assert_eq!(next.nodes[0].sha, pinned);
    assert_eq!(next.layout[0].lane, 0);
    assert_eq!(next.layout.len(), next.nodes.len());
    assert_eq!(next.layout[0].row, first.nodes.len());
}

#[test]
fn layout_bytes_truncate_a_captured_snapshot_with_a_bounded_page() {
    let fixture = Fixture::new();
    let commits = fixture.chain(5);
    assert_eq!(commits.len(), 5);
    let snapshot = git_engine::capture_commit_graph_refs_filtered(fixture.path(), None).unwrap();
    let nodes = git_engine::get_commit_graph_from_snapshot(&snapshot).unwrap();
    assert_eq!(nodes.len(), commits.len());
    let reference_bytes = snapshot.repository_id().len()
        + snapshot
            .tips()
            .iter()
            .map(|tip| {
                tip.name().len()
                    + tip.target_oid().len()
                    + std::mem::size_of::<git_engine::CommitGraphSeedTip>()
            })
            .sum::<usize>();
    let node_bytes = nodes
        .iter()
        .map(|node| {
            serde_json::to_vec(node).unwrap().len()
                + std::mem::size_of::<shared_types::CommitNode>()
                + node.parents.len() * std::mem::size_of::<String>()
                + std::mem::size_of::<usize>()
        })
        .sum::<usize>();
    let layout = git_engine::layout_commits(&nodes, None);
    assert_eq!(layout.len(), commits.len());
    let layout_bytes =
        layout.iter().map(|row| serde_json::to_vec(row).unwrap().len()).sum::<usize>();
    assert!(layout_bytes > 0);
    let limits = GraphPageLimits {
        max_session_bytes: reference_bytes + node_bytes + layout_bytes - 1,
        ..test_limits()
    };
    let session = fixture.session(limits.clone());
    assert!(session.node_count() > 0);
    assert!(session.node_count() < commits.len());
    let mut store = GraphPageStore::new(limits).unwrap();
    let page = store.insert(session, 5).unwrap();
    assert!(matches!(page.truncation, Some(GraphTruncation::ResponseSizeBudgetExhausted)));
    assert_eq!(page.layout.len(), page.nodes.len());
}

#[test]
fn cancellation_stops_capture_before_returning_a_session() {
    let fixture = Fixture::new();
    fixture.chain(300);
    let mut checkpoints = 0;
    let result = GraphPageSession::capture(
        fixture.path(),
        test_limits(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || {
            checkpoints += 1;
            if checkpoints == 3 {
                return Err(Error::JobCancelled {
                    query_key: "graph".to_string(),
                    sequence: 1,
                    reason: "requested".to_string(),
                });
            }
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::JobCancelled { .. })));
    assert_eq!(checkpoints, 3);
}

#[test]
fn more_than_one_hundred_thousand_commits_page_without_rewalking_the_repository() {
    const POPULATION: usize = 100_001;
    let fixture = Fixture::new();
    let expected = fixture.chain(POPULATION);
    assert_eq!(expected.len(), POPULATION);
    let limits = test_limits();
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
    for page_limit in [0, test_limits().max_page_nodes + 1] {
        let mut checkpoints = 0;
        let result = GraphPageSession::capture_for_page(
            "repository-must-not-be-opened",
            test_limits(),
            page_limit,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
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
    assert!(GraphPageSession::capture(
        fixture.path(),
        test_limits(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(())
    )
    .is_err());
}

#[test]
fn seed_filters_remove_exclusive_ancestry_and_head_aliases_but_keep_shared_commits() {
    let fixture = Fixture::new();
    let root = fixture.commit(1, &[], "root");
    let left = fixture.commit(2, &[root], "left");
    let right = fixture.commit(3, &[root], "right");
    fixture.tip("refs/heads/main", left);
    fixture.tip("refs/heads/right", right);
    fixture.repo.set_head("refs/heads/right").unwrap();
    let filter = shared_types::GraphSeedFilter {
        hidden_refs: vec!["refs/heads/right".into()],
        solo_ref: None,
    };
    let snapshot =
        git_engine::capture_commit_graph_refs_filtered(fixture.path(), Some(&filter)).unwrap();
    assert_eq!(snapshot.tips().len(), 1);
    assert_eq!(snapshot.tips()[0].name(), "refs/heads/main");
    let nodes =
        git_engine::get_commit_graph_from_snapshot_with_cache(&snapshot, vec![]).unwrap().nodes;
    assert_eq!(nodes.len(), 2);
    assert!(nodes.iter().any(|node| node.sha == root.to_string()));
    assert!(nodes.iter().all(|node| node.sha != right.to_string()));
    fixture.tip("refs/heads/also-right", right);
    let snapshot =
        git_engine::capture_commit_graph_refs_filtered(fixture.path(), Some(&filter)).unwrap();
    let nodes =
        git_engine::get_commit_graph_from_snapshot_with_cache(&snapshot, vec![]).unwrap().nodes;
    assert_eq!(nodes.len(), 3);
    assert!(nodes.iter().any(|node| node.sha == right.to_string()));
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
        git_engine::GitEnvironmentPolicy::ScrubInherited,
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
            git_engine::GitEnvironmentPolicy::ScrubInherited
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
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
    assert_eq!(rest.nodes.len() + first.nodes.len(), chain.len());
    assert_eq!(rest.nodes.len(), 2);
    assert!(rest.nodes.iter().all(|node| node.sha != other.to_string()));
}

#[test]
fn canonical_commit_id_is_a_valid_solo_graph_seed() {
    let fixture = Fixture::new();
    let chain = fixture.chain(3);
    assert_eq!(chain.len(), 3);
    let filter = shared_types::GraphSeedFilter {
        hidden_refs: Vec::new(),
        solo_ref: Some(chain[1].to_string()),
    };
    let snapshot =
        git_engine::capture_commit_graph_refs_filtered(fixture.path(), Some(&filter)).unwrap();
    assert_eq!(snapshot.tips().len(), 1);
    assert_eq!(snapshot.tips()[0].target_oid(), chain[1].to_string());
    let nodes = git_engine::get_commit_graph_from_snapshot(&snapshot).unwrap();
    assert_eq!(nodes.len(), 2);
    assert!(nodes.iter().any(|node| node.sha == chain[0].to_string()));
    assert!(nodes.iter().any(|node| node.sha == chain[1].to_string()));
}

#[test]
fn canonical_hidden_commit_id_excludes_matching_seed() {
    let fixture = Fixture::new();
    let chain = fixture.chain(3);
    assert_eq!(chain.len(), 3);
    let other = fixture.commit(8, &[], "other");
    fixture.tip("refs/heads/other", other);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let filter =
        shared_types::GraphSeedFilter { hidden_refs: vec![other.to_string()], solo_ref: None };
    let snapshot =
        git_engine::capture_commit_graph_refs_filtered(fixture.path(), Some(&filter)).unwrap();
    assert!(!snapshot.tips().is_empty());
    assert!(snapshot.tips().iter().all(|tip| tip.target_oid() != other.to_string()));
    let nodes = git_engine::get_commit_graph_from_snapshot(&snapshot).unwrap();
    assert_eq!(nodes.len(), chain.len());
    assert!(nodes.iter().all(|node| node.sha != other.to_string()));
}

#[test]
fn filters_refuse_invalid_or_empty_selection_and_clear_restores_all_refs() {
    let fixture = Fixture::new();
    fixture.chain(2);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let filters = [
        shared_types::GraphSeedFilter {
            hidden_refs: vec!["refs/heads/main".into()],
            solo_ref: None,
        },
        shared_types::GraphSeedFilter {
            hidden_refs: vec![],
            solo_ref: Some("refs/heads/missing".into()),
        },
        shared_types::GraphSeedFilter { hidden_refs: vec!["main".into()], solo_ref: None },
    ];
    let mut refusals = 0;
    for filter in &filters {
        assert!(matches!(
            git_engine::capture_commit_graph_refs_filtered(fixture.path(), Some(filter)),
            Err(Error::Validation { .. })
        ));
        refusals += 1;
    }
    assert_eq!(refusals, 3);
    let snapshot = git_engine::capture_commit_graph_refs(fixture.path()).unwrap();
    assert_eq!(snapshot.tips().len(), 2);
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

struct SkewedLanes {
    merge: Oid,
    feature: Oid,
    hidden: Oid,
}

fn skewed_lanes(fixture: &Fixture) -> SkewedLanes {
    let root = fixture.commit_as(10 * DAY, &[], "root", BOB);
    let m1 = fixture.commit_as(12 * DAY, &[root], "m1", ALICE);
    let m2 = fixture.commit_as(14 * DAY, &[m1], "m2", BOB);
    let s1 = fixture.commit_as(15 * DAY, &[m2], "s1", ALICE);
    let m3 = fixture.commit_as(16 * DAY, &[m2], "m3", ALICE);
    let s2 = fixture.commit_as(16 * DAY, &[s1], "s2", BOB);
    let s3 = fixture.commit_as(16 * DAY - 2 * HOUR, &[s2], "s3", ALICE);
    let m4 = fixture.commit_as(18 * DAY, &[m3], "m4", BOB);
    let s4 = fixture.commit_as(18 * DAY, &[s3], "s4", ALICE);
    let f1 = fixture.commit_as(19 * DAY, &[m4], "f1", ALICE);
    let m5 = fixture.commit_as(20 * DAY, &[m4], "m5", ALICE);
    let s5 = fixture.commit_as(20 * DAY, &[s4], "s5", BOB);
    let f2 = fixture.commit_as(21 * DAY - HOUR, &[f1], "f2", BOB);
    let m6 = fixture.commit_as(22 * DAY, &[m5], "m6", BOB);
    let merge = fixture.commit_as(24 * DAY, &[m6, s5], "merge", ALICE);
    let feature = fixture.commit_as(24 * DAY, &[f2], "f3", ALICE);
    fixture.tip("refs/heads/main", merge);
    fixture.tip("refs/heads/feature", feature);
    fixture.tip("refs/heads/old", m1);
    SkewedLanes { merge, feature, hidden: m1 }
}

fn case_page(
    store: &GraphPageStore,
    fixture: &Fixture,
    case: &LogCase,
    graph: bool,
    cursor: Option<GraphCursor>,
    limit: u32,
) -> Result<GraphPage, Error> {
    store.streamed_log_page(
        fixture.path(),
        &GraphPageRequest { pinned_sha: None, seed_filter: case.seed_filter(), cursor, limit },
        &case.positive,
        &case.filter,
        graph,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
}

fn reachable_commits(fixture: &Fixture, tips: &[String]) -> HashSet<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(fixture.path())
        .arg("rev-list")
        .args(tips)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect()
}

fn page_without_emitted_history(
    fixture: &Fixture,
    case: &LogCase,
    graph: bool,
    limit: u32,
) -> (Vec<String>, usize, usize) {
    let order = if graph { vec!["--format=%H", "--topo-order"] } else { vec!["--format=%H"] };
    let expected: Vec<String> =
        git_log_output(fixture, &order, case).lines().map(str::to_owned).collect();
    assert_eq!(expected.len(), case.commits);
    let kept = case.positive.iter().chain(&case.hidden).cloned().collect::<HashSet<_>>();
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut shas = Vec::new();
    let mut deleted = HashSet::new();
    let mut pages = 0;
    let mut cursor = None;
    loop {
        let page = case_page(&store, fixture, case, graph, cursor, limit).unwrap();
        assert!(!page.nodes.is_empty());
        assert_eq!(page.has_more, page.next_cursor.is_some());
        shas.extend(page_shas(&page));
        pages += 1;
        assert!(pages <= case.commits);
        assert_eq!(shas, expected[..shas.len()], "graph={graph} page={pages}");
        let Some(next) = page.next_cursor else { break };
        let needed = reachable_commits(fixture, &frontier_queue(&next));
        for sha in &shas {
            if !kept.contains(sha) && !needed.contains(sha) && deleted.insert(sha.clone()) {
                remove_loose_commit(fixture, Oid::from_str(sha).unwrap());
            }
        }
        cursor = Some(next);
    }
    assert_eq!(shas, expected);
    (shas, pages, deleted.len())
}

#[test]
fn deep_dated_and_topo_pages_match_stock_git_without_reading_emitted_commits() {
    const EXPECTED_CASES: usize = 8;
    let mut cases = 0;
    let mut deleted = 0;
    for graph in [false, true] {
        for author in [None, Some(ALICE)] {
            for hide in [false, true] {
                let fixture = Fixture::new();
                let lanes = skewed_lanes(&fixture);
                let hidden = if hide { vec![lanes.hidden] } else { Vec::new() };
                let tips = [lanes.merge, lanes.feature];
                let probe = LogCase::tips(&tips, &hidden, author, 0);
                let commits = git_log_output(&fixture, &["--format=%H"], &probe).lines().count();
                assert!(commits >= MIN_DEEP_PAGES * DEEP_PAGE_LIMIT as usize);
                let case = LogCase::tips(&tips, &hidden, author, commits);
                let (shas, pages, removed) =
                    page_without_emitted_history(&fixture, &case, graph, DEEP_PAGE_LIMIT);
                assert_eq!(shas.len(), commits);
                assert!(pages >= MIN_DEEP_PAGES, "graph={graph} author={author:?} hide={hide}");
                assert!(removed > 0, "graph={graph} author={author:?} hide={hide}");
                deleted += removed;
                cases += 1;
            }
        }
    }
    assert_eq!(cases, EXPECTED_CASES);
    assert!(deleted > EXPECTED_CASES);
}

#[cfg(unix)]
#[test]
fn dated_page_reads_no_more_than_the_page_and_frontier() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::counted_dated_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_COUNT_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn filtered_graph_page_batches_git_processes() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::counted_filtered_graph_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_GRAPH_COUNT_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn hidden_ref_graph_page_batches_git_processes() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::counted_filtered_graph_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_GRAPH_COUNT_WORKER", "1")
        .env("GV_GRAPH_HIDDEN_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn hidden_ref_and_author_graph_page_batches_ancestry_queries() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::counted_filtered_graph_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_GRAPH_COUNT_WORKER", "1")
        .env("GV_GRAPH_HIDDEN_WORKER", "1")
        .env("GV_GRAPH_AUTHOR_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn merge_parent_author_graph_page_batches_ancestry_queries() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::counted_filtered_graph_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_GRAPH_COUNT_WORKER", "1")
        .env("GV_GRAPH_MERGE_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

fn stock_graph_rows(fixture: &Fixture, case: &LogCase) -> Vec<(String, Vec<String>)> {
    git_log_output(fixture, &["--topo-order", "--format=%H %P"], case)
        .lines()
        .map(|line| {
            let mut fields = line.split_whitespace().map(str::to_owned);
            let sha = fields.next().unwrap();
            (sha, fields.collect())
        })
        .collect()
}

fn assert_filtered_graph_matches_stock_git(fixture: &Fixture, case: &LogCase) {
    let rows = stock_graph_rows(fixture, case);
    assert_eq!(rows.len(), case.commits);
    let shown = rows.iter().map(|(sha, _)| sha.as_str()).collect::<HashSet<_>>();
    let with_edge = rows
        .iter()
        .filter(|(_, parents)| parents.iter().any(|parent| shown.contains(parent.as_str())))
        .count();
    assert!(with_edge >= 1, "no stock row draws an edge");
    assert!(rows.len() > with_edge, "every stock row draws an edge");
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let page = case_page(&store, fixture, case, true, None, case.commits as u32).unwrap();
    assert!(!page.has_more);
    let nodes =
        page.nodes.iter().map(|node| (node.sha.clone(), node.parents.clone())).collect::<Vec<_>>();
    assert_eq!(nodes, rows);
    let text = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        false,
        &case.hidden,
        &case.filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert_eq!(text, git_log_output(fixture, &["--no-decorate", "--graph", "--topo-order"], case));
    assert_paged_log_matches_unpaged(fixture, case);
}

#[test]
fn filtered_graph_merge_with_one_matching_parent_matches_stock_git() {
    let fixture = Fixture::new();
    let root = fixture.commit_as(1, &[], "root", ALICE);
    let left = fixture.commit_as(2, &[root], "left", ALICE);
    let right = fixture.commit_as(3, &[root], "right", BOB);
    let merge = fixture.commit_as(4, &[left, right], "merge", ALICE);
    let skipped = fixture.commit_as(5, &[merge], "skipped", BOB);
    let tip = fixture.commit_as(6, &[skipped], "tip", ALICE);
    fixture.tip("refs/heads/main", tip);
    assert_filtered_graph_matches_stock_git(&fixture, &LogCase::new(tip, &[], Some(ALICE), 4));
}

#[test]
fn filtered_graph_merge_with_two_matching_parents_matches_stock_git() {
    let fixture = Fixture::new();
    let root = fixture.commit_as(1, &[], "root", BOB);
    let left = fixture.commit_as(2, &[root], "left", ALICE);
    let right = fixture.commit_as(3, &[root], "right", ALICE);
    let merge = fixture.commit_as(4, &[left, right], "merge", ALICE);
    fixture.tip("refs/heads/main", merge);
    assert_filtered_graph_matches_stock_git(&fixture, &LogCase::new(merge, &[], Some(ALICE), 3));
}

#[test]
fn filtered_graph_roots_draw_no_edge_like_stock_git() {
    let fixture = Fixture::new();
    let root = fixture.commit_as(1, &[], "root", ALICE);
    let child = fixture.commit_as(3, &[root], "child", ALICE);
    let orphan = fixture.commit_as(2, &[], "orphan", ALICE);
    let unmatched = fixture.commit_as(4, &[], "unmatched", BOB);
    fixture.tip("refs/heads/main", child);
    fixture.tip("refs/heads/orphan", orphan);
    fixture.tip("refs/heads/unmatched", unmatched);
    let tips = [child, orphan, unmatched];
    assert_filtered_graph_matches_stock_git(&fixture, &LogCase::tips(&tips, &[], Some(ALICE), 3));
}

#[test]
fn filtered_graph_hidden_ref_parent_matches_stock_git() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(1, &[], "base", ALICE);
    let hidden = fixture.commit_as(2, &[base], "hidden", ALICE);
    let feature = fixture.commit_as(3, &[hidden], "feature", ALICE);
    let next = fixture.commit_as(4, &[feature], "next", ALICE);
    let merge = fixture.commit_as(5, &[next, hidden], "merge", ALICE);
    fixture.tip("refs/heads/main", merge);
    fixture.tip("refs/heads/hidden", hidden);
    assert_filtered_graph_matches_stock_git(&fixture, &LogCase::new(merge, &[hidden], None, 3));
    assert_filtered_graph_matches_stock_git(
        &fixture,
        &LogCase::new(merge, &[hidden], Some(ALICE), 3),
    );
}

#[test]
fn filtered_graph_since_and_until_excluded_parents_match_stock_git() {
    const SINCE: &str = "1970-01-03 12:00:00 +0000";
    const UNTIL: &str = "1970-01-06 00:00:00 +0000";
    let fixture = Fixture::new();
    let first = fixture.commit_as(DAY + HOUR, &[], "first", ALICE);
    let second = fixture.commit_as(2 * DAY + HOUR, &[first], "second", ALICE);
    let third = fixture.commit_as(3 * DAY + HOUR, &[second], "third", ALICE);
    let fourth = fixture.commit_as(4 * DAY + HOUR, &[third], "fourth", ALICE);
    let old = fixture.commit_as(DAY + 2 * HOUR, &[], "old", ALICE);
    let merge = fixture.commit_as(5 * DAY + HOUR, &[fourth, old], "merge", ALICE);
    fixture.tip("refs/heads/main", merge);
    let since = LogCase {
        positive: vec![merge.to_string()],
        hidden: Vec::new(),
        filter: LogFilter { since: Some(SINCE.to_owned()), ..LogFilter::default() },
        commits: 3,
    };
    assert_filtered_graph_matches_stock_git(&fixture, &since);
    let skewed = fixture.commit_as(9 * DAY, &[first], "skewed", ALICE);
    let child = fixture.commit_as(4 * DAY + HOUR, &[skewed], "child", ALICE);
    let tip = fixture.commit_as(4 * DAY + 2 * HOUR, &[child], "tip", ALICE);
    fixture.tip("refs/heads/skewed", tip);
    let until = LogCase {
        positive: vec![tip.to_string()],
        hidden: Vec::new(),
        filter: LogFilter { until: Some(UNTIL.to_owned()), ..LogFilter::default() },
        commits: 3,
    };
    assert_filtered_graph_matches_stock_git(&fixture, &until);
}

#[test]
fn filtered_graph_matching_parent_on_the_next_page_matches_stock_git() {
    let fixture = Fixture::new();
    let root = fixture.commit_as(1, &[], "root", ALICE);
    let first = fixture.commit_as(2, &[root], "first", ALICE);
    let skipped = fixture.commit_as(3, &[first], "skipped", BOB);
    let second = fixture.commit_as(4, &[skipped], "second", ALICE);
    let side = fixture.commit_as(5, &[first], "side", ALICE);
    let merge = fixture.commit_as(6, &[second, side], "merge", ALICE);
    let tip = fixture.commit_as(7, &[merge], "tip", ALICE);
    fixture.tip("refs/heads/main", tip);
    let case = LogCase::new(tip, &[], Some(ALICE), 6);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first_page = case_page(&store, &fixture, &case, true, None, 1).unwrap();
    assert_eq!(page_shas(&first_page), vec![tip.to_string()]);
    assert_eq!(first_page.nodes[0].parents, vec![merge.to_string()]);
    assert!(first_page.has_more);
    let second_page = case_page(&store, &fixture, &case, true, first_page.next_cursor, 1).unwrap();
    assert_eq!(page_shas(&second_page), vec![merge.to_string()]);
    assert_filtered_graph_matches_stock_git(&fixture, &case);
}

#[test]
fn matching_descendant_from_another_root_preserves_filtered_parent() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(65, &[], "base", BOB);
    let shared = fixture.commit_as(98, &[base], "shared", BOB);
    let left = fixture.commit_as(63, &[shared], "left", ALICE);
    let right_base = fixture.commit_as(95, &[shared], "right base", BOB);
    let right = fixture.commit_as(56, &[right_base], "right", BOB);
    let first_match = fixture.commit_as(1, &[left, right_base], "first match", ALICE);
    let other_match = fixture.commit_as(59, &[right], "other match", ALICE);
    let first_root =
        fixture.commit_as(82, &[right_base, other_match, first_match], "first root", BOB);
    let descendant = fixture.commit_as(99, &[first_match], "matching descendant", ALICE);
    let second_root = fixture.commit_as(11, &[shared, descendant], "second root", BOB);
    let first_tip = fixture.commit_as(83, &[first_root], "first tip", ALICE);
    let second_tip = fixture.commit_as(12, &[second_root], "second tip", ALICE);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = [first_tip.to_string(), second_tip.to_string()];
    let pages =
        assert_streamed_graph_text_matches_stock_git(&store, &fixture, &positive, &filter, 8);
    let page = pages[0].clone();
    assert!(page.nodes.len() > positive.len());
    let mut expected_page = page.clone();
    for node in &mut expected_page.nodes {
        let mut visible = Vec::new();
        for parent in &node.parents {
            let output = Command::new("git")
                .args([
                    "-C",
                    fixture.path(),
                    "rev-list",
                    "--max-count=1",
                    "--topo-order",
                    "--author=Alice",
                    parent,
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            let selected = String::from_utf8(output.stdout).unwrap().trim().to_owned();
            if !selected.is_empty() && !visible.contains(&selected) {
                visible.push(selected);
            }
        }
        node.parents = visible;
    }
    let first_expected =
        expected_page.nodes.iter().find(|node| node.sha == first_tip.to_string()).unwrap();
    assert_eq!(first_expected.parents, vec![first_match.to_string()]);
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[cfg(unix)]
#[test]
fn shared_match_merge_page_uses_bounded_git_queries() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::ambiguous_merge_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_AMBIGUOUS_MERGE_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn ambiguous_merge_page_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_AMBIGUOUS_MERGE_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let shared_match = fixture.commit_as(1, &[base], "shared match", ALICE);
    let mut tips = Vec::new();
    let mut merges = Vec::new();
    for index in 0..OVER_BUDGET_EQUAL_DATE_MERGES {
        let second = fixture.commit_as(1, &[base], &format!("second {index}"), ALICE);
        let merge = fixture.commit_as(2, &[shared_match, second], &format!("merge {index}"), BOB);
        merges.push(merge);
        tips.push(fixture.commit_as(3, &[merge], &format!("tip {index}"), ALICE));
    }
    assert_eq!(tips.len(), OVER_BUDGET_EQUAL_DATE_MERGES);
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        OVER_BUDGET_EQUAL_DATE_MERGES as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), OVER_BUDGET_EQUAL_DATE_MERGES);
    assert_eq!(merges.len(), OVER_BUDGET_EQUAL_DATE_MERGES);
    let mut expected_page = page.clone();
    for node in &mut expected_page.nodes {
        let parent = node.parents.first().unwrap();
        assert!(merges.iter().any(|merge| parent == &merge.to_string()));
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                parent,
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("queries");
    let script = "#!/bin/sh\ncase \"$1\" in\n  rev-list) printf '1\\n' >> \"$GV_COUNT_FILE\" ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let text = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(text, expected);
    let queries = std::fs::read_to_string(&counts).unwrap().lines().count();
    assert!(queries > 0);
    assert!(queries <= MAX_BATCHED_GRAPH_ANCESTRY_QUERIES, "started {queries} ancestry queries");
}

#[test]
fn distant_merge_parent_matches_stock_git_beyond_the_first_batch() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "matching base", ALICE);
    let mut previous = base;
    let mut merged_ancestors = 0;
    for index in 0..DISTANT_MERGE_CHAIN_LENGTH {
        let parents = if index.is_multiple_of(DISTANT_MERGE_INTERVAL) {
            let side = fixture.commit_as(index as i64 + 1, &[base], "side ancestry", BOB);
            merged_ancestors += 1;
            vec![previous, side]
        } else {
            vec![previous]
        };
        previous = fixture.commit_as(index as i64 + 1, &parents, "distant", BOB);
    }
    assert!(merged_ancestors > 1);
    let mut tips = Vec::new();
    let mut merges = Vec::new();
    for index in 0..DISTANT_FILTERED_BRANCHES {
        let side = fixture.commit_as(1, &[base], &format!("side {index}"), BOB);
        let merge = fixture.commit_as(
            DISTANT_MERGE_CHAIN_LENGTH as i64 + 1,
            &[previous, side],
            &format!("merge {index}"),
            BOB,
        );
        let tip = fixture.commit_as(
            DISTANT_MERGE_CHAIN_LENGTH as i64 + 2,
            &[merge],
            &format!("tip {index}"),
            ALICE,
        );
        merges.push(merge);
        tips.push(tip);
    }
    assert_eq!(tips.len(), DISTANT_FILTERED_BRANCHES);
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        DISTANT_FILTERED_BRANCHES as u32,
    );
    let page = pages[0].clone();
    assert_eq!(page.nodes.len(), DISTANT_FILTERED_BRANCHES);
    let mut expected_page = page.clone();
    for node in &mut expected_page.nodes {
        assert_eq!(node.parents.len(), 1);
        assert!(merges.iter().any(|merge| node.parents[0] == merge.to_string()));
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &node.parents[0],
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let selected = String::from_utf8(output.stdout).unwrap();
        assert_eq!(selected.trim(), base.to_string());
        node.parents = vec![selected.trim().to_owned()];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn distant_ambiguous_merge_parent_uses_its_own_topological_order() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(65, &[], "base", BOB);
    let shared = fixture.commit_as(98, &[base], "shared", BOB);
    let left = fixture.commit_as(63, &[shared], "left", ALICE);
    let right_base = fixture.commit_as(95, &[shared], "right base", BOB);
    let right = fixture.commit_as(56, &[right_base], "right", BOB);
    let first_match = fixture.commit_as(1, &[left, right_base], "first match", ALICE);
    let other_match = fixture.commit_as(59, &[right], "other match", ALICE);
    let mut distant = first_match;
    for index in 0..DISTANT_MERGE_CHAIN_LENGTH {
        distant = fixture.commit_as(index as i64 + 100, &[distant], "distant", BOB);
    }
    let first_root = fixture.commit_as(82, &[right_base, other_match, distant], "first root", BOB);
    let second_root = fixture.commit_as(11, &[shared, first_match], "second root", BOB);
    let first_tip = fixture.commit_as(83, &[first_root], "first tip", ALICE);
    let second_tip = fixture.commit_as(12, &[second_root], "second tip", ALICE);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = [first_tip.to_string(), second_tip.to_string()];
    let pages =
        assert_streamed_graph_text_matches_stock_git(&store, &fixture, &positive, &filter, 8);
    let page = pages[0].clone();
    assert!(page.nodes.len() > positive.len());
    let mut expected_page = page.clone();
    for node in &mut expected_page.nodes {
        let mut visible = Vec::new();
        for parent in &node.parents {
            let output = Command::new("git")
                .args([
                    "-C",
                    fixture.path(),
                    "rev-list",
                    "--max-count=1",
                    "--topo-order",
                    "--author=Alice",
                    parent,
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            let selected = String::from_utf8(output.stdout).unwrap().trim().to_owned();
            if !selected.is_empty() && !visible.contains(&selected) {
                visible.push(selected);
            }
        }
        node.parents = visible;
    }
    let first_expected =
        expected_page.nodes.iter().find(|node| node.sha == first_tip.to_string()).unwrap();
    assert_eq!(first_expected.parents, vec![first_match.to_string()]);
    assert_ne!(first_match, other_match);
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn shared_match_respects_git_replacement_topology() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let first = fixture.commit_as(100, &[base], "first", ALICE);
    let second = fixture.commit_as(1, &[base], "second", ALICE);
    let merge = fixture.commit_as(101, &[first, base], "merge", BOB);
    let replacement = fixture.commit_as(101, &[first, second], "replacement", BOB);
    fixture.repo.reference(&format!("refs/replace/{merge}"), replacement, true, "test").unwrap();
    let other = fixture.commit_as(2, &[second, first], "other", BOB);
    let first_tip = fixture.commit_as(102, &[merge], "first tip", ALICE);
    let other_tip = fixture.commit_as(3, &[other], "other tip", ALICE);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let positive = [first_tip.to_string(), other_tip.to_string()];
    let pages =
        assert_streamed_graph_text_matches_stock_git(&store, &fixture, &positive, &filter, 8);
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), positive.len());
    let output = Command::new("git")
        .args([
            "-C",
            fixture.path(),
            "rev-list",
            "--max-count=1",
            "--topo-order",
            "--author=Alice",
            &merge.to_string(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let winner = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    assert_eq!(winner, second.to_string());
    let mut expected_page = page.clone();
    let first_node =
        expected_page.nodes.iter_mut().find(|node| node.sha == first_tip.to_string()).unwrap();
    assert_eq!(first_node.parents, vec![merge.to_string()]);
    first_node.parents = vec![winner];
    let other_node =
        expected_page.nodes.iter_mut().find(|node| node.sha == other_tip.to_string()).unwrap();
    other_node.parents = vec![first.to_string()];
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn distant_shared_match_batch_does_not_restart_root_walks() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let shared_match = fixture.commit_as(1, &[base], "shared match", ALICE);
    let mut distant = shared_match;
    for index in 0..DISTANT_SHARED_MATCH_CHAIN_LENGTH {
        distant = fixture.commit_as(index as i64 + 2, &[distant], "distant", BOB);
    }
    let mut tips = Vec::new();
    for index in 0..OVER_BUDGET_EQUAL_DATE_MERGES {
        let independent = fixture.commit_as(1, &[base], &format!("independent {index}"), ALICE);
        let merge = fixture.commit_as(
            DISTANT_SHARED_MATCH_CHAIN_LENGTH as i64 + 2,
            &[independent, distant],
            &format!("merge {index}"),
            BOB,
        );
        tips.push(fixture.commit_as(
            DISTANT_SHARED_MATCH_CHAIN_LENGTH as i64 + 3,
            &[merge],
            &format!("tip {index}"),
            ALICE,
        ));
    }
    assert_eq!(tips.len(), OVER_BUDGET_EQUAL_DATE_MERGES);
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut page = streamed_page(
        &store,
        &fixture,
        &positive,
        &filter,
        true,
        None,
        OVER_BUDGET_EQUAL_DATE_MERGES as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), positive.len());
    let rendered = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert!(!rendered.is_empty());
}

#[test]
fn shared_merge_ancestry_is_resolved_once_for_many_roots() {
    assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
        true,
        false,
        SHARED_MERGE_CHAIN_LENGTH,
    );
}

#[test]
fn shared_merge_ancestry_is_resolved_with_unique_parent_first() {
    assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
        false,
        false,
        SHARED_MERGE_CHAIN_LENGTH,
    );
}

#[test]
fn shared_merge_ancestry_with_distinct_matches_and_pending_sides_matches_stock_git() {
    assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
        false,
        true,
        SHARED_MERGE_CHAIN_LENGTH,
    );
}

#[test]
fn shared_merge_ancestry_stays_within_record_visit_budget() {
    assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
        true,
        true,
        SHARED_MERGE_STRESS_CHAIN_LENGTH,
    );
}

#[test]
fn shared_independent_branches_do_not_rescan_unreachable_records() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", ALICE);
    let mut branches = Vec::new();
    for branch in 0..SHARED_INDEPENDENT_BRANCHES {
        let mut tip = fixture.commit_as(1, &[base], &format!("branch {branch} match"), ALICE);
        for index in 0..SHARED_INDEPENDENT_BRANCH_LENGTH {
            tip = fixture.commit_as(
                index as i64 + 1,
                &[tip],
                &format!("branch {branch} commit {index}"),
                BOB,
            );
        }
        branches.push(tip);
    }
    assert_eq!(branches.len(), SHARED_INDEPENDENT_BRANCHES);
    let root_time = SHARED_INDEPENDENT_BRANCH_LENGTH as i64 + 2;
    let roots = [
        fixture.commit_as(root_time, &branches, "first root", BOB),
        fixture.commit_as(root_time + 1, &branches, "second root", BOB),
    ];
    let tips = [
        fixture.commit_as(root_time + 2, &[roots[0]], "first tip", ALICE),
        fixture.commit_as(root_time + 3, &[roots[1]], "second tip", ALICE),
    ];
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        tips.len() as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), tips.len());
    let mut expected_page = page.clone();
    for (tip, root) in tips.iter().zip(roots) {
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents.len(), 1);
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
    assert_eq!(shared_entry_batch_record_scans(), 0);
}

fn shared_entry_batch_record_scans() -> usize {
    let source = include_str!("../src/graph_pages.rs");
    let batch = source.split("let roots = walk_roots.as_slice();").nth(1).unwrap();
    let batch = batch.split("for (root_index, root) in roots.iter().enumerate()").next().unwrap();
    batch.matches("record_order.iter()").count()
}

#[test]
fn shared_matching_parent_keeps_first_parent_priority() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let shared = fixture.commit_as(10, &[base], "shared match", ALICE);
    let mut tips = Vec::new();
    let mut roots = Vec::new();
    for index in 0..SHARED_MERGE_ROOTS {
        let older = fixture.commit_as(1, &[base], &format!("older match {index}"), ALICE);
        let root = fixture.commit_as(11, &[shared, older], &format!("root {index}"), BOB);
        roots.push((root, older));
        tips.push(fixture.commit_as(12, &[root], &format!("tip {index}"), ALICE));
    }
    assert_eq!((roots.len(), tips.len()), (SHARED_MERGE_ROOTS, SHARED_MERGE_ROOTS));
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        SHARED_MERGE_ROOTS as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), SHARED_MERGE_ROOTS);
    let mut expected_page = page.clone();
    for (tip, (root, older)) in tips.iter().zip(&roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let winner = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        assert_eq!(winner, older.to_string());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![root.to_string()]);
        node.parents = vec![winner];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
    assert_eq!(shared_entry_batch_record_scans(), 0);
}

#[test]
fn shared_parent_order_is_independent_of_another_roots_descendant() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let shared = fixture.commit_as(10, &[base], "shared match", ALICE);
    let older = fixture.commit_as(1, &[base], "older match", ALICE);
    let descendant = fixture.commit_as(11, &[older], "older descendant", BOB);
    let roots = [
        fixture.commit_as(12, &[shared, older], "first root", BOB),
        fixture.commit_as(13, &[descendant, shared], "second root", BOB),
    ];
    let tips = [
        fixture.commit_as(14, &[roots[0]], "first tip", ALICE),
        fixture.commit_as(15, &[roots[1]], "second tip", ALICE),
    ];
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages =
        assert_streamed_graph_text_matches_stock_git(&store, &fixture, &positive, &filter, 8);
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), tips.len());
    let mut expected_page = page.clone();
    for (tip, root) in tips.iter().zip(roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![root.to_string()]);
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    assert_eq!(
        expected_page.nodes.iter().find(|node| node.sha == tips[0].to_string()).unwrap().parents,
        vec![older.to_string()]
    );
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn shared_merge_roots_stay_within_the_runtime_visit_budget() {
    assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
        false,
        true,
        SHARED_MERGE_STRESS_CHAIN_LENGTH,
    );
}

#[test]
fn shared_merge_entries_bound_actual_ancestry_visits() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base match", ALICE);
    let other_match = fixture.commit_as(1, &[base], "other match", ALICE);
    let mut shared = fixture.commit_as(2, &[base, other_match], "shared merge", BOB);
    for index in 0..SHARED_UNCACHED_CHAIN_LENGTH {
        shared = fixture.commit_as(index as i64 + 3, &[shared], "shared chain", BOB);
    }
    let mut roots = Vec::new();
    let mut tips = Vec::new();
    for index in 0..SHARED_MERGE_ROOTS / SHARED_ENTRY_ROOTS {
        let side = fixture.commit_as(
            SHARED_UNCACHED_SIDE_TIME,
            &[],
            &format!("entry side {index}"),
            ALICE,
        );
        let entry = fixture.commit_as(
            SHARED_UNCACHED_CHAIN_LENGTH as i64 + 3,
            &[shared, side],
            &format!("shared entry {index}"),
            BOB,
        );
        for root_index in 0..SHARED_ENTRY_ROOTS {
            let root = fixture.commit_as(
                SHARED_UNCACHED_CHAIN_LENGTH as i64 + 4,
                &[entry],
                &format!("root {index} {root_index}"),
                BOB,
            );
            tips.push(fixture.commit_as(
                SHARED_UNCACHED_CHAIN_LENGTH as i64 + 5,
                &[root],
                &format!("tip {index} {root_index}"),
                ALICE,
            ));
            roots.push(root);
        }
    }
    assert_eq!((roots.len(), tips.len()), (SHARED_MERGE_ROOTS, SHARED_MERGE_ROOTS));
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        SHARED_MERGE_ROOTS as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), SHARED_MERGE_ROOTS);
    let mut expected_page = page.clone();
    for (tip, root) in tips.iter().zip(&roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let rendered = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    let actual = rendered.resolved_parents;
    let ancestry_visits = rendered.selection_steps;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
    assert!(
        ancestry_visits
            > SHARED_MERGE_ROOTS
                + SHARED_MERGE_ROOTS / SHARED_ENTRY_ROOTS
                + SHARED_MERGE_DISTINCT_MATCHES
                + SHARED_UNCACHED_MERGE_COUNT
    );
    assert!(
        ancestry_visits <= SHARED_MERGE_ROOTS * MAX_SHARED_UNCACHED_VISITS_PER_ROOT,
        "visited {ancestry_visits} ancestry records"
    );
}

#[test]
fn shared_merge_visit_counter_includes_repeated_root_visits() {
    let source = include_str!("../src/graph_pages.rs");
    let selector = source.split("fn first_shared_graph_parents(").nth(1).unwrap();
    let selector = selector.split("fn graph_record_reaches(").next().unwrap();
    let visit = selector.split("visits += 1;").nth(1).unwrap();
    let count = visit.split("let parents = selection_parents").next().unwrap();
    assert!(count.contains("*selection_steps += 1;"));
    assert!(!count.contains("selection_visited.insert(oid)"));
    assert!(count.contains("*selection_steps > visit_budget"));
}

#[test]
fn shared_matching_parent_uses_stock_topology_with_newer_second_parent() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let shared = fixture.commit_as(1, &[base], "shared match", ALICE);
    let mut roots = Vec::new();
    let mut tips = Vec::new();
    for index in 0..SHARED_SECOND_PARENT_ROOTS {
        let newer = fixture.commit_as(10, &[base], &format!("newer {index}"), ALICE);
        let root = fixture.commit_as(11, &[shared, newer], &format!("root {index}"), BOB);
        roots.push(root);
        tips.push(fixture.commit_as(12, &[root], &format!("tip {index}"), ALICE));
    }
    assert_eq!((roots.len(), tips.len()), (SHARED_SECOND_PARENT_ROOTS, SHARED_SECOND_PARENT_ROOTS));
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        SHARED_SECOND_PARENT_ROOTS as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), SHARED_SECOND_PARENT_ROOTS);
    let mut expected_page = page.clone();
    for (tip, root) in tips.iter().zip(&roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let winner = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        assert_ne!(winner, shared.to_string());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![root.to_string()]);
        node.parents = vec![winner];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn shared_ancestry_visit_set_is_bounded_by_records() {
    assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
        false,
        true,
        SHARED_MERGE_STRESS_CHAIN_LENGTH,
    );
}

#[test]
fn shared_parent_waits_for_independent_branch_with_newer_match() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let shared_match = fixture.commit_as(8, &[base], "shared match", ALICE);
    let shared_head = fixture.commit_as(9, &[shared_match], "shared head", BOB);
    let mut roots = Vec::new();
    let mut tips = Vec::new();
    for index in 0..SHARED_SECOND_PARENT_ROOTS {
        let other_match = fixture.commit_as(1, &[base], &format!("other match {index}"), ALICE);
        let other_head = fixture.commit_as(10, &[other_match], &format!("other head {index}"), BOB);
        let root = fixture.commit_as(11, &[other_head, shared_head], &format!("root {index}"), BOB);
        roots.push(root);
        tips.push(fixture.commit_as(12, &[root], &format!("tip {index}"), ALICE));
    }
    assert_eq!((roots.len(), tips.len()), (SHARED_SECOND_PARENT_ROOTS, SHARED_SECOND_PARENT_ROOTS));
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        SHARED_SECOND_PARENT_ROOTS as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), tips.len());
    let mut expected_page = page.clone();
    for (tip, root) in tips.iter().zip(&roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let winner = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        assert_eq!(winner, shared_match.to_string());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![root.to_string()]);
        node.parents = vec![winner];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

fn assert_shared_merge_ancestry_is_resolved_once_for_many_roots(
    shared_parent_first: bool,
    distinct_matches: bool,
    chain_length: usize,
) {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "shared match", ALICE);
    let mut shared = base;
    for index in 0..chain_length {
        let author =
            if distinct_matches && index < SHARED_MERGE_DISTINCT_MATCHES { ALICE } else { BOB };
        let side = fixture.commit_as(index as i64 + 1, &[shared], "side", author);
        shared = fixture.commit_as(index as i64 + 1, &[shared, side], "shared merge", BOB);
    }
    let mut tips = Vec::new();
    let mut roots = Vec::new();
    for index in 0..SHARED_MERGE_ROOTS {
        let side = fixture.commit_as(1, &[], &format!("root side {index}"), ALICE);
        let parents = if shared_parent_first { [shared, side] } else { [side, shared] };
        let root = fixture.commit_as(
            chain_length as i64 + 1,
            &parents,
            &format!("root merge {index}"),
            BOB,
        );
        roots.push(root);
        tips.push(fixture.commit_as(
            chain_length as i64 + 2,
            &[root],
            &format!("tip {index}"),
            ALICE,
        ));
    }
    assert_eq!((tips.len(), roots.len()), (SHARED_MERGE_ROOTS, SHARED_MERGE_ROOTS));
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        SHARED_MERGE_ROOTS as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), SHARED_MERGE_ROOTS);
    let mut expected_page = page.clone();
    for (tip, root) in tips.iter().zip(&roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &root.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents.len(), 1);
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
    assert_eq!(shared_entry_batch_record_scans(), 0);
}

#[test]
fn distant_filtered_parents_span_more_than_ten_thousand_commits() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "matching base", ALICE);
    let mut tips = Vec::new();
    for branch in 0..DISTANT_FILTERED_BRANCHES {
        let mut previous = base;
        for index in 0..DISTANT_FILTERED_BRANCH_LENGTH {
            previous = fixture.commit_as(
                index as i64 + 1,
                &[previous],
                &format!("branch {branch} commit {index}"),
                BOB,
            );
        }
        tips.push(fixture.commit_as(
            DISTANT_FILTERED_BRANCH_LENGTH as i64 + 1,
            &[previous],
            &format!("matching tip {branch}"),
            ALICE,
        ));
    }
    assert_eq!(tips.len(), DISTANT_FILTERED_BRANCHES);
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        DISTANT_FILTERED_BRANCHES as u32,
    );
    let page = pages[0].clone();
    assert_eq!(page.nodes.len(), DISTANT_FILTERED_BRANCHES);
    let mut expected_page = page.clone();
    for node in &mut expected_page.nodes {
        assert_eq!(node.parents.len(), 1);
        node.parents = vec![base.to_string()];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn graph_parent_walk_defaults_to_five_seconds() {
    const PRODUCTION_PARENT_WALK_TIME: Duration = Duration::from_secs(5);
    let limits = GraphPageLimits::default();
    assert_eq!(limits.max_parent_walk_time, Some(PRODUCTION_PARENT_WALK_TIME));
    assert_eq!(
        limits.parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited).time_budget,
        Some(PRODUCTION_PARENT_WALK_TIME)
    );
}

#[cfg(unix)]
#[test]
fn filtered_graph_parent_scan_has_a_time_budget() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let first = fixture.commit_as(1, &[base], "first", ALICE);
    let second = fixture.commit_as(2, &[base], "second", ALICE);
    let merge = fixture.commit_as(3, &[first, second], "merge", BOB);
    let tip = fixture.commit_as(4, &[merge], "tip", ALICE);
    let side_tip = fixture.commit_as(5, &[first], "side tip", ALICE);
    fixture.tip("refs/heads/main", tip);
    fixture.tip("refs/heads/side", side_tip);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let page = streamed_page(
        &store,
        &fixture,
        &[tip.to_string(), side_tip.to_string()],
        &filter,
        true,
        None,
        2,
    );
    assert_eq!(page.nodes.len(), 2);
    let limits = GraphPageLimits { max_parent_walk_time: Some(Duration::ZERO), ..test_limits() };
    for (node_count, hidden_refs) in [(1, vec![]), (2, vec![]), (2, vec![base.to_string()])] {
        let mut selected_page = page.clone();
        selected_page.nodes.truncate(node_count);
        assert_eq!(selected_page.nodes.len(), node_count);
        assert!(selected_page.nodes.iter().all(|node| !node.parents.is_empty()));
        let result = git_engine::render_graph_page(
            fixture.path(),
            None,
            &selected_page,
            true,
            &hidden_refs,
            &filter,
            limits.parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
        );
        assert!(
            matches!(result, Err(Error::Validation { reason }) if reason.contains("page time budget"))
        );
    }
    let store = GraphPageStore::new_portable(limits).unwrap();
    let result = store.streamed_log_page(
        fixture.path(),
        &GraphPageRequest { cursor: None, limit: 2, pinned_sha: None, seed_filter: None },
        &[tip.to_string(), side_tip.to_string()],
        &filter,
        true,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason.contains("page time budget"))
    );
}

#[cfg(unix)]
#[test]
fn first_page_parent_does_not_scan_a_resolved_unrelated_branch() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::delayed_graph_parent_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_DELAYED_PARENT_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn delayed_graph_parent_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_DELAYED_PARENT_WORKER").as_deref() != Ok("1") {
        return;
    }

    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", ALICE);
    let first_parent = fixture.commit_as(1, &[base], "first parent", BOB);
    let first_tip = fixture.commit_as(2_000, &[first_parent], "first tip", ALICE);
    let mut unrelated = base;
    for index in 0..DELAYED_GRAPH_BRANCH_LENGTH {
        unrelated = fixture.commit_as(index as i64 + 10, &[unrelated], "unrelated", BOB);
    }
    let unrelated_match = fixture.commit_as(1_000, &[unrelated], "match", ALICE);
    let second_tip = fixture.commit_as(1_999, &[unrelated_match], "second tip", ALICE);
    fixture.tip("refs/heads/main", first_tip);
    fixture.tip("refs/heads/side", second_tip);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let page = streamed_page(
        &store,
        &fixture,
        &[first_tip.to_string(), second_tip.to_string()],
        &filter,
        true,
        None,
        2,
    );
    assert_eq!(page.nodes.len(), 2);
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("records");
    let script = "#!/bin/sh\ncase \"$1\" in\n  rev-list)\n    \"$GV_REAL_GIT\" \"$@\" | while IFS= read -r line; do\n      printf '%s\\n' \"$line\"\n      printf '1\\n' >> \"$GV_COUNT_FILE\"\n    done\n    exit $?\n    ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let text = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert!(!text.is_empty());
    let records = std::fs::read_to_string(&counts).unwrap();
    let record_count = records.lines().count();
    assert!(record_count > 0);
    assert!(
        record_count <= MAX_DELAYED_GRAPH_PARENT_RECORDS,
        "read {record_count} graph parent records"
    );
}

#[test]
fn additional_root_does_not_change_a_merge_parents_first_match() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let left = fixture.commit_as(1, &[base], "left", ALICE);
    let right = fixture.commit_as(2, &[base], "right", ALICE);
    let merge = fixture.commit_as(100, &[left, right], "merge", BOB);
    let delaying_root = fixture.commit_as(1, &[right], "delaying root", BOB);
    let main_tip = fixture.commit_as(102, &[merge], "main tip", ALICE);
    let side_tip = fixture.commit_as(101, &[delaying_root], "side tip", ALICE);
    fixture.tip("refs/heads/main", main_tip);
    fixture.tip("refs/heads/side", side_tip);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &[main_tip.to_string(), side_tip.to_string()],
        &filter,
        DEEP_PAGE_LIMIT,
    );
    let mut page = pages[0].clone();
    assert_eq!(page.nodes.len(), DEEP_PAGE_LIMIT as usize);
    assert!(page.has_more);
    assert!(pages.len() > 1);
    assert_eq!(
        page.nodes
            .iter()
            .filter(|node| node.sha == main_tip.to_string() || node.sha == side_tip.to_string())
            .count(),
        1
    );
    page.nodes = pages
        .iter()
        .flat_map(|page| &page.nodes)
        .filter(|node| node.sha == main_tip.to_string() || node.sha == side_tip.to_string())
        .cloned()
        .collect();
    assert_eq!(page.nodes.len(), 2);
    let output = Command::new("git")
        .args([
            "-C",
            fixture.path(),
            "rev-list",
            "--max-count=1",
            "--topo-order",
            "--author=Alice",
            &merge.to_string(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), right.to_string());
    let mut expected_page = page.clone();
    let main =
        expected_page.nodes.iter_mut().find(|node| node.sha == main_tip.to_string()).unwrap();
    assert_eq!(main.parents, vec![merge.to_string()]);
    main.parents = vec![right.to_string()];
    let side =
        expected_page.nodes.iter_mut().find(|node| node.sha == side_tip.to_string()).unwrap();
    assert_eq!(side.parents, vec![delaying_root.to_string()]);
    side.parents = vec![right.to_string()];
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn matching_root_still_delays_another_merges_filtered_parent() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let left = fixture.commit_as(1, &[base], "left", ALICE);
    let right = fixture.commit_as(2, &[base], "right", ALICE);
    let merge = fixture.commit_as(100, &[left, right], "merge", BOB);
    let delaying_match = fixture.commit_as(0, &[right], "delaying match", ALICE);
    let delaying_root = fixture.commit_as(1, &[delaying_match, base], "delaying merge", BOB);
    let main_tip = fixture.commit_as(102, &[merge], "main tip", ALICE);
    let side_tip = fixture.commit_as(101, &[delaying_root], "side tip", ALICE);
    fixture.tip("refs/heads/main", main_tip);
    fixture.tip("refs/heads/side", side_tip);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &[main_tip.to_string(), side_tip.to_string()],
        &filter,
        DEEP_PAGE_LIMIT,
    );
    let mut page = pages[0].clone();
    assert_eq!(page.nodes.len(), DEEP_PAGE_LIMIT as usize);
    assert!(page.has_more);
    assert!(pages.len() > 1);
    assert_eq!(
        page.nodes
            .iter()
            .filter(|node| node.sha == main_tip.to_string() || node.sha == side_tip.to_string())
            .count(),
        1
    );
    page.nodes = pages
        .iter()
        .flat_map(|page| &page.nodes)
        .filter(|node| node.sha == main_tip.to_string() || node.sha == side_tip.to_string())
        .cloned()
        .collect();
    assert_eq!(page.nodes.len(), 2);
    let output = Command::new("git")
        .args([
            "-C",
            fixture.path(),
            "rev-list",
            "--max-count=1",
            "--topo-order",
            "--author=Alice",
            &merge.to_string(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let selected = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    assert_eq!(selected, right.to_string());
    let mut expected_page = page.clone();
    let main =
        expected_page.nodes.iter_mut().find(|node| node.sha == main_tip.to_string()).unwrap();
    assert_eq!(main.parents, vec![merge.to_string()]);
    main.parents = vec![selected];
    let side =
        expected_page.nodes.iter_mut().find(|node| node.sha == side_tip.to_string()).unwrap();
    assert_eq!(side.parents, vec![delaying_root.to_string()]);
    side.parents = vec![delaying_match.to_string()];
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn disjoint_root_does_not_choose_another_merges_filtered_parent() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "base", BOB);
    let left = fixture.commit_as(1, &[base], "left", ALICE);
    let right = fixture.commit_as(2, &[base], "right", ALICE);
    let merge = fixture.commit_as(100, &[left, right], "main merge", BOB);
    let main_tip = fixture.commit_as(102, &[merge], "main tip", ALICE);
    let other_base = fixture.commit_as(0, &[], "other base", BOB);
    let other_left = fixture.commit_as(99, &[other_base], "other left", ALICE);
    let other_right = fixture.commit_as(101, &[other_base], "other right", ALICE);
    let other_merge = fixture.commit_as(101, &[other_left, other_right], "other merge", BOB);
    let side_tip = fixture.commit_as(103, &[other_merge], "side tip", ALICE);
    fixture.tip("refs/heads/main", main_tip);
    fixture.tip("refs/heads/side", side_tip);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &[main_tip.to_string(), side_tip.to_string()],
        &filter,
        DEEP_PAGE_LIMIT,
    );
    let mut page = pages[0].clone();
    assert_eq!(page.nodes.len(), DEEP_PAGE_LIMIT as usize);
    assert!(page.has_more);
    assert!(pages.len() > 1);
    assert_eq!(
        page.nodes
            .iter()
            .filter(|node| node.sha == main_tip.to_string() || node.sha == side_tip.to_string())
            .count(),
        1
    );
    page.nodes = pages
        .iter()
        .flat_map(|page| &page.nodes)
        .filter(|node| node.sha == main_tip.to_string() || node.sha == side_tip.to_string())
        .cloned()
        .collect();
    assert_eq!(page.nodes.len(), 2);
    let mut expected_page = page.clone();
    for (tip, parent) in [(main_tip, merge), (side_tip, other_merge)] {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &parent.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![parent.to_string()]);
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
    let source = include_str!("../src/graph_pages.rs");
    let resolver = source.split("fn read_matching_graph_parents(").nth(1).unwrap();
    let resolver = resolver.split("fn graph_record_reaches(").next().unwrap();
    assert!(!resolver.contains("exact_nodes"));
}

#[test]
fn merge_waits_for_both_branches_before_selecting_a_shared_match() {
    let fixture = Fixture::new();
    let shared = fixture.commit_as(0, &[], "shared match", ALICE);
    let left_match = fixture.commit_as(1, &[shared], "left match", ALICE);
    let right = fixture.commit_as(2, &[shared], "right", BOB);
    let merge = fixture.commit_as(3, &[left_match, right], "merge", BOB);
    let tip = fixture.commit_as(4, &[merge], "tip", ALICE);
    let other = fixture.commit_as(5, &[shared], "other", ALICE);
    fixture.tip("refs/heads/main", tip);
    fixture.tip("refs/heads/other", other);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &[tip.to_string(), other.to_string()],
        &filter,
        2,
    );
    let page = pages[0].clone();
    assert_eq!(page.nodes.len(), 2);
    let tip_node = page.nodes.iter().find(|node| node.sha == tip.to_string()).unwrap();
    assert_eq!(tip_node.parents, vec![merge.to_string()]);
    let output = Command::new("git")
        .args([
            "-C",
            fixture.path(),
            "rev-list",
            "--max-count=1",
            "--topo-order",
            "--author=Alice",
            &merge.to_string(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), left_match.to_string());
    let mut expected_page = page.clone();
    let tip_node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
    tip_node.parents = vec![left_match.to_string()];
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
}

#[test]
fn converged_filtered_parents_reuse_shared_ancestry() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "visible base", ALICE);
    let mut chain_tip = base;
    for index in 0..CONVERGED_FILTERED_CHAIN {
        chain_tip = fixture.commit_as(index as i64 + 1, &[chain_tip], "shared chain", BOB);
    }
    let mut tips = Vec::new();
    for index in 0..CONVERGED_FILTERED_PARENTS {
        let side = fixture.commit_as(index as i64 + 1, &[base], "side", BOB);
        let merge = fixture.commit_as(index as i64 + 1, &[chain_tip, side], "merge", BOB);
        tips.push(fixture.commit_as(index as i64 + 2, &[merge], "visible tip", ALICE));
    }
    assert_eq!(tips.len(), CONVERGED_FILTERED_PARENTS);
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let page = streamed_page(
        &store,
        &fixture,
        &positive,
        &filter,
        true,
        None,
        CONVERGED_FILTERED_PARENTS as u32,
    );
    assert_eq!(page.nodes.len(), CONVERGED_FILTERED_PARENTS);
    let text = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert!(!text.is_empty());
    let source = include_str!("../src/graph_pages.rs");
    let batch = source.split("fn read_matching_graph_parents(").nth(1).unwrap();
    let batch = batch.split("fn render_batched_log_bodies(").next().unwrap();
    assert!(!batch.contains("carriers.entry"));
    assert!(!batch.contains("for root in roots {\n        let mut pending"));
}

#[test]
fn ambiguous_filtered_parents_reuse_shared_unmatched_ancestry() {
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "visible base", ALICE);
    let mut chain_tip = base;
    for index in 0..CONVERGED_FILTERED_CHAIN {
        chain_tip = fixture.commit_as(index as i64 + 1, &[chain_tip], "shared chain", BOB);
    }
    let mut tips = Vec::new();
    let mut merges = Vec::new();
    for index in 0..CONVERGED_FILTERED_PARENTS {
        let left = fixture.commit_as(
            CONVERGED_FILTERED_CHAIN as i64 + 1,
            &[base],
            &format!("left {index}"),
            ALICE,
        );
        let right = fixture.commit_as(
            CONVERGED_FILTERED_CHAIN as i64 + 2,
            &[base],
            &format!("right {index}"),
            ALICE,
        );
        let merge = fixture.commit_as(
            CONVERGED_FILTERED_CHAIN as i64 + 3,
            &[left, right, chain_tip],
            &format!("merge {index}"),
            BOB,
        );
        merges.push(merge);
        tips.push(fixture.commit_as(
            CONVERGED_FILTERED_CHAIN as i64 + 4,
            &[merge],
            &format!("tip {index}"),
            ALICE,
        ));
    }
    assert_eq!(
        (tips.len(), merges.len()),
        (CONVERGED_FILTERED_PARENTS, CONVERGED_FILTERED_PARENTS)
    );
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        (CONVERGED_FILTERED_PARENTS * AMBIGUOUS_ROOT_PAGE_MULTIPLIER as usize) as u32,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), CONVERGED_FILTERED_PARENTS);
    let mut expected_page = page.clone();
    for (tip, merge) in tips.iter().zip(&merges) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &merge.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![merge.to_string()]);
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let actual = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(actual, expected);
    let source = include_str!("../src/graph_pages.rs");
    let resolver = source.split("fn read_matching_graph_parents(").nth(1).unwrap();
    let resolver = resolver.split("fn graph_record_reaches(").next().unwrap();
    assert!(resolver.contains("cutoffs.push(*parent)"));
    let exact = source.split("fn exact_graph_parent(").nth(1).unwrap();
    let exact = exact.split("fn read_matching_graph_parents(").next().unwrap();
    assert!(exact.contains("chain(cutoffs.iter().map(Oid::to_string))"));
    let merged = source.split("fn first_matching_merged_parents(").nth(1).unwrap();
    let merged = merged.split("fn exact_graph_parent(").next().unwrap();
    assert_eq!(merged.matches("walk.deadline()?").count(), 1);
}

#[test]
fn ambiguous_root_cutoffs_do_not_restart_ancestry_walks() {
    let source = include_str!("../src/graph_pages.rs");
    let resolver = source.split("fn read_matching_graph_parents(").nth(1).unwrap();
    let resolver = resolver.split("fn graph_record_reaches(").next().unwrap();
    assert_eq!(resolver.matches("let mut visited = HashSet::new();").count(), 1);
    assert!(!resolver.contains("let mut pending = parents.clone()"));
}

#[cfg(unix)]
#[test]
fn ambiguous_roots_exclude_the_shared_unmatched_chain() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::ambiguous_unmatched_chain_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_UNMATCHED_CHAIN_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn nested_ambiguous_roots_exclude_the_shared_unmatched_chain() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "graph_pages::nested_ambiguous_unmatched_chain_worker", "--nocapture"])
        .env("GV_NESTED_UNMATCHED_CHAIN_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn nested_ambiguous_unmatched_chain_worker() {
    ambiguous_shared_chain_worker("GV_NESTED_UNMATCHED_CHAIN_WORKER", BOB, true);
}

#[cfg(unix)]
#[test]
fn ambiguous_unmatched_chain_worker() {
    ambiguous_shared_chain_worker("GV_UNMATCHED_CHAIN_WORKER", BOB, false);
}

#[cfg(unix)]
#[test]
fn ambiguous_roots_exclude_the_shared_matching_chain() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::ambiguous_matching_chain_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_MATCHING_CHAIN_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn ambiguous_matching_chain_worker() {
    ambiguous_shared_chain_worker("GV_MATCHING_CHAIN_WORKER", ALICE, false);
}

#[cfg(unix)]
fn ambiguous_shared_chain_worker(worker: &str, base_author: &str, nested_root: bool) {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var(worker).as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let base = fixture.commit_as(0, &[], "shared base", base_author);
    let mut chain_tip = base;
    for index in 0..CONVERGED_FILTERED_CHAIN {
        chain_tip = fixture.commit_as(index as i64 + 1, &[chain_tip], "shared chain", BOB);
    }
    let mut tips = Vec::new();
    let mut merges = Vec::new();
    let mut roots = Vec::new();
    for index in 0..UNMATCHED_SHARED_ROOTS {
        let left = fixture.commit_as(1, &[base], &format!("left {index}"), ALICE);
        let right = fixture.commit_as(2, &[base], &format!("right {index}"), ALICE);
        let nested = fixture.commit_as(3, &[left, chain_tip], &format!("nested {index}"), BOB);
        let merge = fixture.commit_as(4, &[nested, right], &format!("merge {index}"), BOB);
        merges.push(merge);
        let root = if nested_root {
            fixture.commit_as(5, &[merge], &format!("outer {index}"), BOB)
        } else {
            merge
        };
        roots.push(root);
        tips.push(fixture.commit_as(6, &[root], &format!("tip {index}"), ALICE));
    }
    assert_eq!(
        (tips.len(), merges.len(), roots.len()),
        (UNMATCHED_SHARED_ROOTS, UNMATCHED_SHARED_ROOTS, UNMATCHED_SHARED_ROOTS)
    );
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let pages = assert_streamed_graph_text_matches_stock_git(
        &store,
        &fixture,
        &positive,
        &filter,
        UNMATCHED_SHARED_ROOTS as u32 * AMBIGUOUS_ROOT_PAGE_MULTIPLIER,
    );
    let mut page = pages[0].clone();
    page.nodes.retain(|node| positive.contains(&node.sha));
    assert_eq!(page.nodes.len(), UNMATCHED_SHARED_ROOTS);
    let mut expected_page = page.clone();
    for ((tip, merge), root) in tips.iter().zip(&merges).zip(&roots) {
        let output = Command::new("git")
            .args([
                "-C",
                fixture.path(),
                "rev-list",
                "--max-count=1",
                "--topo-order",
                "--author=Alice",
                &merge.to_string(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let node = expected_page.nodes.iter_mut().find(|node| node.sha == tip.to_string()).unwrap();
        assert_eq!(node.parents, vec![root.to_string()]);
        node.parents = vec![String::from_utf8(output.stdout).unwrap().trim().to_owned()];
    }
    let expected = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &expected_page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("exact-queries");
    let script = "#!/bin/sh\ncase \" $* \" in\n  *\" rev-list \"*) printf '1\\n' >> \"$GV_COUNT_FILE\" ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let rendered = git_engine::render_graph_page_with_details(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap()
    .resolved_parents;
    assert_eq!(rendered, expected);
    let queries = std::fs::read_to_string(&counts).unwrap().lines().count();
    assert!(queries > 0);
    assert!(queries <= MAX_BATCHED_GRAPH_ANCESTRY_QUERIES);
}

#[test]
fn filtered_graph_parent_batch_has_no_per_parent_revwalk() {
    let source = include_str!("../src/graph_pages.rs");
    let batch = source.split("fn first_matching_graph_parents(").nth(1).unwrap();
    let batch = batch.split("fn render_batched_log_bodies(").next().unwrap();
    assert!(!batch.contains(".revwalk()"));
    assert!(!batch.contains("graph_descendant_of"));
}

#[test]
fn unrelated_merge_candidates_do_not_repeat_ancestry_walks() {
    let source = include_str!("../src/graph_pages.rs");
    let resolver = source.split("fn read_matching_graph_parents(").nth(1).unwrap();
    let resolver = resolver.split("fn render_batched_log_bodies(").next().unwrap();
    assert!(!resolver.contains("graph_reaches_ancestor("));
}

#[test]
fn merge_heavy_parent_batch_does_not_query_each_candidate_ancestry() {
    let source = include_str!("../src/graph_pages.rs");
    let resolver = source.split("fn read_matching_graph_parents(").nth(1).unwrap();
    let resolver = resolver.split("fn render_batched_log_bodies(").next().unwrap();
    assert!(!resolver.contains(".revwalk()"));
    assert!(!resolver.contains("repo.find_commit("));
}

#[test]
fn linear_graph_parent_batch_uses_the_bounded_stream() {
    let source = include_str!("../src/graph_pages.rs");
    let batch = source.split("fn graph_matching_oids(").nth(1).unwrap();
    let batch = batch.split("fn first_matching_merged_parents(").next().unwrap();
    assert!(batch.contains("read_line_before("));
    assert!(!batch.contains(".output()"));
}

#[cfg(unix)]
#[test]
fn filtered_merge_parent_lookup_reads_only_matching_prefix() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::lazy_filtered_merge_parent_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_LAZY_FILTERED_MERGE_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn lazy_filtered_merge_parent_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_LAZY_FILTERED_MERGE_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let mut old = fixture.commit_as(1, &[], "old", ALICE);
    for index in 1..LAZY_MATCH_HISTORY_LENGTH {
        old = fixture.commit_as(index as i64 + 1, &[old], "old", ALICE);
    }
    let left = fixture.commit_as(LAZY_MATCH_HISTORY_LENGTH as i64 + 1, &[old], "left", ALICE);
    let right = fixture.commit_as(LAZY_MATCH_HISTORY_LENGTH as i64 + 1, &[old], "right", ALICE);
    let tip = fixture.commit_as(LAZY_MATCH_HISTORY_LENGTH as i64 + 2, &[left, right], "tip", ALICE);
    fixture.tip("refs/heads/main", tip);
    let filter = LogFilter {
        author: Some(ALICE.to_owned()),
        since: Some("1970-01-01 00:00:00 +0000".to_owned()),
        ..LogFilter::default()
    };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut page = streamed_page(&store, &fixture, &[tip.to_string()], &filter, true, None, 2);
    page.nodes.retain(|node| node.sha == tip.to_string());
    assert_eq!(page.nodes.len(), 1);
    assert_eq!(page.nodes[0].parents.len(), 2);
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("matching-records");
    let script = "#!/bin/sh\ncase \" $* \" in\n  *\" rev-list \"*\" --author=Alice \"*)\n    \"$GV_REAL_GIT\" \"$@\" | while IFS= read -r line; do\n      printf '%s\\n' \"$line\"\n      printf '1\\n' >> \"$GV_COUNT_FILE\"\n    done\n    exit $?\n    ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let actual = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    let expected = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert_eq!(actual, expected);
    let record_count = std::fs::read_to_string(&counts).unwrap().lines().count();
    assert!(record_count > 0);
    assert!(record_count <= MAX_LAZY_MATCH_RECORDS, "read {record_count} matching records");
}

#[cfg(unix)]
#[test]
fn filtered_merge_parent_lookup_stops_at_last_early_match() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::last_early_filtered_merge_parent_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_LAST_EARLY_MATCH_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn last_early_filtered_merge_parent_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_LAST_EARLY_MATCH_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let mut old = fixture.commit_as(1, &[], "old", BOB);
    for index in 1..LAZY_MATCH_HISTORY_LENGTH {
        old = fixture.commit_as(index as i64 + 1, &[old], "old", BOB);
    }
    let left = fixture.commit_as(LAZY_MATCH_HISTORY_LENGTH as i64 + 1, &[old], "left", ALICE);
    let right = fixture.commit_as(LAZY_MATCH_HISTORY_LENGTH as i64 + 1, &[old], "right", ALICE);
    let tip = fixture.commit_as(LAZY_MATCH_HISTORY_LENGTH as i64 + 2, &[left, right], "tip", ALICE);
    fixture.tip("refs/heads/main", tip);
    let filter = LogFilter {
        author: Some(ALICE.to_owned()),
        since: Some("1970-01-01 00:00:00 +0000".to_owned()),
        ..LogFilter::default()
    };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let mut page = streamed_page(&store, &fixture, &[tip.to_string()], &filter, true, None, 2);
    page.nodes.retain(|node| node.sha == tip.to_string());
    assert_eq!(page.nodes.len(), 1);
    assert_eq!(page.nodes[0].parents.len(), LAST_EARLY_MATCH_COUNT);
    let expected = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &LogFilter::default(),
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("matching-records");
    let script = format!(
        r#"#!/bin/sh
case " $* " in
  *" --author=Alice "*)
    case " $* " in
      *" --format=%H %ct %P "*)
    "$GV_REAL_GIT" "$@" | {{
      seen=0
      while IFS= read -r line; do
        printf '%s\n' "$line"
        printf '1\n' >> "$GV_COUNT_FILE"
        seen=$((seen + 1))
        if [ "$seen" -eq {LAST_EARLY_MATCH_COUNT} ]; then
          printf 'invalid filtered tail\n'
          break
        fi
      done
    }}
    exit $?
        ;;
    esac
    ;;
esac
exec "$GV_REAL_GIT" "$@"
"#
    );
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let actual = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert_eq!(actual, expected);
    let record_count = std::fs::read_to_string(&counts).unwrap().lines().count();
    assert_eq!(record_count, LAST_EARLY_MATCH_COUNT);
}

#[cfg(unix)]
#[test]
fn filtered_graph_parent_scan_stops_near_page_boundary() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_pages::bounded_filtered_graph_page_worker",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GV_BOUNDED_FILTERED_WORKER", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[cfg(unix)]
#[test]
fn bounded_filtered_graph_page_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_BOUNDED_FILTERED_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let mut commits = Vec::new();
    for index in 0..BOUNDED_FILTERED_CHAIN_LENGTH {
        let parents: Vec<Oid> = commits.last().copied().into_iter().collect();
        let author = if index.is_multiple_of(2) { ALICE } else { BOB };
        commits.push(fixture.commit_as(index as i64, &parents, "commit", author));
    }
    assert_eq!(commits.len(), BOUNDED_FILTERED_CHAIN_LENGTH);
    let tip = *commits.last().unwrap();
    fixture.tip("refs/heads/main", tip);
    let filter = LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let page = streamed_page(
        &store,
        &fixture,
        &[tip.to_string()],
        &filter,
        true,
        None,
        BOUNDED_FILTERED_PAGE_LIMIT,
    );
    assert_eq!(page.nodes.len(), BOUNDED_FILTERED_PAGE_LIMIT as usize);
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("records");
    let script = "#!/bin/sh\ncase \"$1\" in\n  rev-list)\n    \"$GV_REAL_GIT\" \"$@\" | while IFS= read -r line; do\n      printf '%s\\n' \"$line\"\n      printf '1\\n' >> \"$GV_COUNT_FILE\"\n    done\n    exit $?\n    ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let text = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        true,
        &[],
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert!(!text.is_empty());
    let records = std::fs::read_to_string(&counts).unwrap();
    let record_count = records.lines().count();
    assert!(record_count > 0);
    assert!(
        record_count <= MAX_BOUNDED_FILTERED_RECORDS,
        "read {record_count} graph parent records"
    );
}

#[cfg(unix)]
#[test]
fn counted_filtered_graph_page_worker() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("GV_GRAPH_COUNT_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let mut commits = Vec::new();
    let merge_worker = std::env::var("GV_GRAPH_MERGE_WORKER").as_deref() == Ok("1");
    if merge_worker {
        let root = fixture.commit_as(0, &[], "root", ALICE);
        commits.push(root);
        for index in 1..BATCHED_GRAPH_CHAIN_LENGTH {
            let side = fixture.commit_as(index as i64, &[root], "side", BOB);
            let merge =
                fixture.commit_as(index as i64, &[*commits.last().unwrap(), side], "merge", BOB);
            commits.push(fixture.commit_as(index as i64, &[merge], "commit", ALICE));
        }
    } else {
        for index in 0..BATCHED_GRAPH_CHAIN_LENGTH {
            let parents: Vec<Oid> = commits.last().copied().into_iter().collect();
            let author = if index.is_multiple_of(2) { ALICE } else { BOB };
            commits.push(fixture.commit_as(index as i64, &parents, "commit", author));
        }
    }
    assert_eq!(commits.len(), BATCHED_GRAPH_CHAIN_LENGTH);
    let tip = *commits.last().unwrap();
    fixture.tip("refs/heads/main", tip);
    let hidden_worker = std::env::var("GV_GRAPH_HIDDEN_WORKER").as_deref() == Ok("1");
    let hidden_refs = if hidden_worker {
        let hidden = fixture.commit(-1, &[], "unrelated");
        fixture.tip("refs/heads/unrelated", hidden);
        vec![hidden.to_string()]
    } else {
        Vec::new()
    };
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("processes");
    let script = "#!/bin/sh\ncase \" $* \" in\n  *\" log \"*) echo log >> \"$GV_GRAPH_COUNT_FILE\" ;;\n  *\" rev-list \"*) echo rev-list >> \"$GV_GRAPH_COUNT_FILE\" ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_GRAPH_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let author_worker = std::env::var("GV_GRAPH_AUTHOR_WORKER").as_deref() == Ok("1");
    let filter = if hidden_worker && !author_worker {
        LogFilter::default()
    } else {
        LogFilter { author: Some(ALICE.to_owned()), ..LogFilter::default() }
    };
    let positive = vec![tip.to_string()];
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let page = store
        .streamed_log_page(
            fixture.path(),
            &GraphPageRequest {
                pinned_sha: None,
                seed_filter: hidden_worker
                    .then(|| GraphSeedFilter { hidden_refs: hidden_refs.clone(), solo_ref: None }),
                cursor: None,
                limit: BATCHED_GRAPH_PAGE_LIMIT,
            },
            &positive,
            &filter,
            true,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(page.nodes.len(), BATCHED_GRAPH_PAGE_LIMIT as usize);
    assert_eq!(
        page.nodes.iter().filter(|node| !node.parents.is_empty()).count(),
        BATCHED_GRAPH_PAGE_LIMIT as usize
    );
    let text = git_engine::render_graph_page(
        fixture.path(),
        None,
        &page,
        false,
        &hidden_refs,
        &filter,
        test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
    )
    .unwrap();
    assert!(!text.is_empty());
    if hidden_worker && !author_worker {
        let unfiltered = git_engine::render_graph_page(
            fixture.path(),
            None,
            &page,
            false,
            &[],
            &LogFilter::default(),
            test_limits().parent_walk_options(git_engine::GitEnvironmentPolicy::ScrubInherited),
        )
        .unwrap();
        assert_eq!(text, unfiltered);
    }
    let counts = std::fs::read_to_string(&counts).unwrap();
    let process_count = counts.lines().count();
    let ancestry_queries = counts.lines().filter(|line| *line == "rev-list").count();
    assert!(process_count > 0);
    assert!(ancestry_queries > 0);
    assert!(
        process_count <= MAX_BATCHED_GRAPH_GIT_PROCESSES,
        "started {process_count} git processes"
    );
    assert!(
        ancestry_queries <= MAX_BATCHED_GRAPH_ANCESTRY_QUERIES,
        "started {ancestry_queries} ancestry queries"
    );
}

#[cfg(unix)]
#[test]
fn counted_dated_page_worker() {
    use std::os::unix::fs::PermissionsExt;

    const CHAIN_LENGTH: usize = 300;
    const FIRST_PAGE: u32 = 250;
    const MEASURED_PAGE: u32 = 2;
    if std::env::var("GV_COUNT_WORKER").as_deref() != Ok("1") {
        return;
    }
    let fixture = Fixture::new();
    let commits = fixture.chain(CHAIN_LENGTH);
    let tip = *commits.last().unwrap();
    let case = LogCase::new(tip, &[], None, CHAIN_LENGTH);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = case_page(&store, &fixture, &case, false, None, FIRST_PAGE).unwrap();
    let cursor = first.next_cursor.unwrap();
    let state = cursor_state(&cursor);
    assert!(state["walk"].get("dated").is_some());
    assert!(state["walk"]["dated"]["seen"].as_array().unwrap().len() <= MAX_TEST_SEEN);
    let frontier = frontier_queue(&cursor).len();
    assert_eq!(frontier, 1);
    let directory = tempfile::tempdir().unwrap();
    let wrapper = directory.path().join("git");
    let counts = directory.path().join("reads");
    let script = "#!/bin/sh\ncase \" $* \" in\n  *\" rev-list \"*)\n    output=$(mktemp \"${GV_COUNT_FILE}.XXXXXX\") || exit 1\n    \"$GV_REAL_GIT\" \"$@\" > \"$output\"\n    status=$?\n    wc -l < \"$output\" >> \"$GV_COUNT_FILE\"\n    cat \"$output\"\n    rm \"$output\"\n    exit $status\n    ;;\nesac\nexec \"$GV_REAL_GIT\" \"$@\"\n";
    std::fs::write(&wrapper, script).unwrap();
    let mut permissions = std::fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&wrapper, permissions).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let search_path = std::env::join_paths(
        std::iter::once(directory.path().to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    std::env::set_var("GV_REAL_GIT", git);
    std::env::set_var("GV_COUNT_FILE", &counts);
    std::env::set_var("PATH", search_path);
    let measured = case_page(&store, &fixture, &case, false, Some(cursor), MEASURED_PAGE).unwrap();
    assert_eq!(measured.nodes.len(), MEASURED_PAGE as usize);
    let reads = std::fs::read_to_string(&counts)
        .unwrap()
        .lines()
        .map(|line| line.trim().parse::<usize>().unwrap())
        .sum::<usize>();
    assert!(reads > 0);
    assert!(reads <= MEASURED_PAGE as usize + frontier, "read {reads} commits");
}

#[test]
fn skewed_multi_tip_pages_match_stock_git_text_and_order() {
    let fixture = Fixture::new();
    let lanes = skewed_lanes(&fixture);
    let tips = [lanes.merge, lanes.feature];
    let mut compared = 0;
    for hidden in [Vec::new(), vec![lanes.hidden]] {
        for author in [None, Some(ALICE)] {
            let probe = LogCase::tips(&tips, &hidden, author, 0);
            let commits = git_log_output(&fixture, &["--format=%H"], &probe).lines().count();
            assert!(commits >= MIN_DEEP_PAGES);
            let case = LogCase::tips(&tips, &hidden, author, commits);
            assert_paged_log_matches_unpaged(&fixture, &case);
            compared += 1;
        }
    }
    assert_eq!(compared, 4);
}

#[test]
fn graph_log_with_an_until_bound_pages_to_completion() {
    const CHAIN_LENGTH: usize = 5;
    const UNTIL: &str = "1970-01-04";
    let fixture = Fixture::new();
    let mut parent: Option<Oid> = None;
    for index in 1..=CHAIN_LENGTH {
        let parents: Vec<Oid> = parent.into_iter().collect();
        parent = Some(fixture.commit(index as i64 * DAY, &parents, "commit"));
    }
    let tip = parent.unwrap();
    fixture.tip("refs/heads/main", tip);
    let filter = LogFilter { until: Some(UNTIL.to_owned()), ..LogFilter::default() };
    let case = LogCase {
        positive: vec![tip.to_string()],
        hidden: Vec::new(),
        filter: filter.clone(),
        commits: 0,
    };
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let expected: Vec<String> = git_log_output(&fixture, &["--format=%H", "--topo-order"], &case)
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(expected.len() >= 2);
    let case = LogCase { commits: expected.len(), ..case };
    assert_eq!(collect_filtered_from_cursor(&store, &fixture, &case, true, None, 1), expected);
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
fn future_dated_parent_beyond_the_retained_window_pages_to_completion() {
    const CHAIN_LENGTH: usize = 100;
    const PAGE_LENGTH: u32 = 70;
    let fixture = Fixture::new();
    let base = fixture.commit(10 * DAY, &[], "base");
    let future = fixture.commit(2_000 * DAY, &[base], "future");
    let mut tip = future;
    for index in 0..CHAIN_LENGTH {
        tip = fixture.commit((100 + 2 * index as i64) * DAY, &[tip], "chain");
    }
    fixture.tip("refs/heads/main", tip);
    let case = LogCase::new(tip, &[], None, CHAIN_LENGTH + 2);
    let expected: Vec<String> =
        git_log_output(&fixture, &["--format=%H"], &case).lines().map(str::to_owned).collect();
    assert_eq!(expected.len(), case.commits);
    assert_eq!(expected[CHAIN_LENGTH], future.to_string());
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = case_page(&store, &fixture, &case, false, None, PAGE_LENGTH).unwrap();
    assert_eq!(page_shas(&first), expected[..PAGE_LENGTH as usize]);
    assert!(first.next_cursor.is_some());
    let mut actual = page_shas(&first);
    actual.extend(collect_filtered_from_cursor(
        &store,
        &fixture,
        &case,
        false,
        first.next_cursor,
        PAGE_LENGTH,
    ));
    assert_eq!(actual, expected);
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
    assert!(cursor_state(cursor)["walk"].get("dated").is_some());
    assert!(cursor_state(cursor)["walk"]["dated"]["seen"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry[0] == ancestor.to_string()));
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
fn equal_timestamp_walk_beyond_the_old_seen_budget_stays_resumable() {
    const CHAIN_LENGTH: usize = 2_052;
    const FIRST_PAGE: u32 = 2_048;
    const FOLLOWING_PAGE: u32 = 1;
    let fixture = Fixture::new();
    let mut parent = None;
    for index in 0..CHAIN_LENGTH {
        let parents: Vec<Oid> = parent.into_iter().collect();
        parent = Some(fixture.commit(DAY, &parents, &format!("commit {index}")));
    }
    let tip = parent.unwrap();
    fixture.tip("refs/heads/main", tip);
    let case = LogCase::new(tip, &[], None, CHAIN_LENGTH);
    let expected: Vec<String> =
        git_log_output(&fixture, &["--format=%H"], &case).lines().map(str::to_owned).collect();
    assert_eq!(expected.len(), CHAIN_LENGTH);
    let store = GraphPageStore::new_portable(test_limits()).unwrap();
    let first = case_page(&store, &fixture, &case, false, None, FIRST_PAGE).unwrap();
    assert!(first.next_cursor.is_some());
    let cursor = first.next_cursor.as_ref().unwrap();
    assert!(cursor.position.len() < CURSOR_INPUT_BOUND);
    assert!(cursor_state(cursor)["walk"].get("dated").is_some());
    assert!(cursor_state(cursor)["walk"]["dated"]["seen"].as_array().unwrap().is_empty());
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
    assert_eq!(cursor_state(cursor)["walk"], "replay");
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
