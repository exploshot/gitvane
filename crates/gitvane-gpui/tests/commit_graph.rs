use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_gpui::model::{
    ChangeCounts, CodeSearchEffect, CodeSearchModel, CodeSearchStatus, CommitSelection, FindScope,
    GraphHover, GraphModel, GraphRefAction, GraphRow, GraphStatus, HoverTrack, PageEffect,
    PageRequest, WorktreeReadout, WorktreeRowView, worktree_rows, worktree_status_targets,
};
use gitvane_gpui::model::{Dimming, edge_points, lane_x};
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::theme;
use shared_errors::Error;
use shared_types::{
    BranchRef, CommitNode, GraphCursor, GraphHoverLineage, GraphLayoutEdge, GraphLayoutRow,
    GraphPage, HistorySearchHit, HistorySearchOutcome, RefKind, Signature, Worktree,
    WorktreeUnavailableReason,
};
use workspace_runtime::code_index::{CodeSearchHit, CodeSearchReport};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::graph_rows::{GraphRows, RailLevel, RailSegment, RailStyle, RowRail};

use crate::git_fixture::git;

use crate::support;

const HUGE_HISTORY: usize = 100_000;
const SNAPSHOT: &str = "snapshot";
const PAGE_ROWS: usize = 50;
const VIEWPORT_ROWS: usize = 10;
const RESTART_LIMIT: usize = 4;
const REPLACEMENT_FIRST: usize = 1_000;

fn sha(index: usize) -> String {
    format!("{index:040x}")
}

fn signature() -> Signature {
    Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: 1_700_000_000,
        offset_minutes: 60,
    }
}

fn page(snapshot: &str, first: usize, count: usize, has_more: bool) -> GraphPage {
    let nodes: Vec<CommitNode> = (first..first + count)
        .map(|index| CommitNode {
            sha: sha(index),
            parents: vec![sha(index + 1)],
            author: signature(),
            committer: signature(),
            summary: format!("commit {index}"),
            body: None,
        })
        .collect();
    let layout = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row: first + index,
            lane: 0,
            edges: vec![GraphLayoutEdge {
                parent_sha: sha(first + index + 1),
                parent_lane: 0,
                parent_row: first + index + 1,
            }],
        })
        .collect();
    GraphPage {
        snapshot_id: snapshot.to_owned(),
        refs: Vec::new(),
        nodes,
        layout,
        opening_rails: Vec::new(),
        open_lanes: Default::default(),
        marks: Default::default(),
        next_cursor: has_more.then(|| GraphCursor {
            snapshot_id: snapshot.to_owned(),
            position: sha(first + count),
        }),
        has_more,
        truncation: None,
    }
}

fn issue(model: &mut GraphModel) -> PageRequest {
    model.request().unwrap().unwrap()
}

fn outcome(hits: usize, truncated: bool) -> HistorySearchOutcome {
    HistorySearchOutcome {
        unread: 0,
        older_absent: false,
        hits: (0..hits)
            .map(|index| HistorySearchHit { sha: sha(index), summary: format!("commit {index}") })
            .collect(),
        examined: 10,
        truncated,
    }
}

#[test]
fn code_search_results_map_to_a_status_and_stale_runs_are_dropped() {
    let cases = [
        (outcome(0, false), CodeSearchStatus::Empty, 0),
        (outcome(3, false), CodeSearchStatus::Found, 3),
        (outcome(3, true), CodeSearchStatus::Truncated, 3),
    ];
    let population = cases.len();
    let mut mapped = 0;
    for (found, status, hits) in cases {
        let mut search = CodeSearchModel::default();
        let (generation, _) = search.begin(true, "needle").unwrap();
        assert_eq!(search.apply(generation, Ok(found)), CodeSearchEffect::Applied);
        assert_eq!((search.status(), search.hits().len()), (status, hits));
        mapped += 1;
    }
    assert_eq!(mapped, population);
    assert!(mapped >= 3);
    let mut search = CodeSearchModel::default();
    let (first, _) = search.begin(true, "needle").unwrap();
    search.apply(first, Ok(outcome(1, false)));
    let (second, _) = search.begin(true, "needle").unwrap();
    assert_eq!(search.apply(first, Ok(outcome(5, false))), CodeSearchEffect::Stale);
    assert!(search.hits().is_empty());
    let failure = Error::Validation { reason: "broken".to_owned() };
    assert!(matches!(search.apply(second, Err(failure)), CodeSearchEffect::Failed(_)));
    assert_eq!(search.status(), CodeSearchStatus::Failed);
}

#[test]
fn a_new_search_replaces_the_running_one_and_shows_only_its_own_hits() {
    let mut search = CodeSearchModel::default();
    let (first, _) = search.begin(true, "need").unwrap();
    search.add_hit(first, outcome(1, false).hits.remove(0));
    assert!(search.begin(true, " need ").is_none());
    assert_eq!(search.hits().len(), 1);
    let (second, request) = search.begin(true, "needle").unwrap();
    assert_eq!(request.pattern, "needle");
    search.add_hit(first, outcome(1, false).hits.remove(0));
    assert!(search.hits().is_empty());
    search.add_hit(second, outcome(1, false).hits.remove(0));
    assert_eq!((search.status(), search.hits().len()), (CodeSearchStatus::Searching, 1));
    assert_eq!(search.apply(first, Ok(outcome(5, false))), CodeSearchEffect::Stale);
    assert_eq!(search.apply(second, Ok(outcome(2, false))), CodeSearchEffect::Applied);
    assert_eq!(search.hits().len(), 2);
}

#[test]
fn a_search_mode_takes_no_room_before_it_has_something_to_show() {
    let mut search = CodeSearchModel::default();
    for scope in [FindScope::Files, FindScope::History, FindScope::Filtered] {
        search.set_scope(scope);
        assert!(!search.shows_results());
    }
    search.set_scope(FindScope::History);
    let (generation, _) = search.begin(true, "needle").unwrap();
    assert!(!search.shows_results());
    search.add_hit(generation, outcome(1, false).hits.remove(0));
    assert!(search.shows_results());
}

#[test]
fn a_hidden_history_drops_its_hover_and_ignores_the_late_dimming() {
    let mut track = HoverTrack::default();
    let epoch = track.aim(Some(sha(1))).unwrap();
    let hover = GraphHover::new(sha(1), 1, Default::default(), GraphHoverLineage::Ancestors);
    assert!(track.show(epoch, Some(hover.clone())));
    assert!(track.shown().is_some());
    track.leave();
    assert!(track.shown().is_none());
    assert!(track.target().is_none());
    assert!(!track.show(epoch, Some(hover)));
    assert!(track.shown().is_none());
}

fn found_at(path: &str) -> CodeSearchReport {
    CodeSearchReport {
        hits: vec![CodeSearchHit {
            blob_oid: path.to_owned(),
            path: path.to_owned(),
            first_line: 4,
            last_line: 5,
            score: 1.0,
            text: "other\n    let needle = 1;".to_owned(),
            text_truncated: false,
        }],
        words_only: false,
        truncated: false,
        complete: true,
    }
}

#[test]
fn an_older_current_file_answer_never_replaces_a_newer_one() {
    let mut search = CodeSearchModel::default();
    search.set_scope(FindScope::Files);
    let older = search.begin_files("need").unwrap();
    let newer = search.begin_files("needle").unwrap();
    let applied = search.apply_files(newer, "needle", Ok(found_at("new.rs")));
    assert_eq!(applied, CodeSearchEffect::Applied);
    let late = search.apply_files(older, "need", Ok(found_at("old.rs")));
    assert_eq!(late, CodeSearchEffect::Stale);
    let shown: Vec<(&str, u32)> =
        search.files().iter().map(|found| (found.path.as_str(), found.line)).collect();
    assert_eq!(shown, [("new.rs", 5)]);
}

fn expired() -> Error {
    Error::GraphCursorExpired { snapshot_id: SNAPSHOT.to_owned() }
}

#[test]
fn several_picked_commits_are_applied_oldest_first() {
    let model = loaded(5);
    let selected = [sha(1), sha(3), sha(0)];
    let order: Vec<_> =
        model.oldest_first(&selected).unwrap().into_iter().map(|pick| pick.sha).collect();
    assert_eq!(order, [sha(3), sha(1), sha(0)]);
    assert!(model.oldest_first(&[sha(1), sha(9)]).is_none());
}

#[test]
fn stale_page_never_overwrites_a_newer_load() {
    let mut model = GraphModel::default();
    let first = model.begin_reload();
    let stale = issue(&mut model);
    assert_eq!(stale.generation, first);
    let second = model.begin_reload();
    assert_ne!(first, second);
    assert_eq!(model.apply(first, Ok(page(SNAPSHOT, 0, 5, false))), PageEffect::Stale);
    assert!(model.is_empty());
    let current = issue(&mut model);
    assert_eq!(current.generation, second);
    assert_eq!(model.apply(second, Ok(page(SNAPSHOT, 0, 7, false))), PageEffect::Applied);
    assert_eq!(model.len(), 7);
}

#[test]
fn a_reload_swaps_in_only_when_the_staged_rows_reach_the_old_length() {
    let old = PAGE_ROWS * 2;
    let mut model = loaded(old);
    let generation = model.begin_reload();
    issue(&mut model);
    let first = page(SNAPSHOT, REPLACEMENT_FIRST, PAGE_ROWS, true);
    assert_eq!(model.apply(generation, Ok(first)), PageEffect::Applied);
    assert!(model.staging());
    assert_eq!(model.len(), old);
    assert!(model.locate(&sha(0)).is_some());
    assert!(model.locate(&sha(REPLACEMENT_FIRST)).is_none());
    issue(&mut model);
    let second = page(SNAPSHOT, REPLACEMENT_FIRST + PAGE_ROWS, PAGE_ROWS, true);
    assert_eq!(model.apply(generation, Ok(second)), PageEffect::Applied);
    assert!(!model.staging());
    assert_eq!(model.len(), old);
    assert!(model.locate(&sha(0)).is_none());
    assert!(model.locate(&sha(REPLACEMENT_FIRST)).is_some());
}

#[test]
fn a_failed_staged_reload_keeps_the_old_rows_and_reports_failure() {
    let mut model = loaded(PAGE_ROWS);
    let generation = model.begin_reload();
    issue(&mut model);
    let effect = model.apply(generation, Err(Error::Validation { reason: "boom".to_owned() }));
    assert!(matches!(effect, PageEffect::Failed(_)));
    assert_eq!(model.status(), GraphStatus::Failed);
    assert_eq!(model.len(), PAGE_ROWS);
    assert!(model.locate(&sha(0)).is_some());
    model.begin_reload();
    assert_ne!(model.status(), GraphStatus::Failed);
}

#[test]
fn a_cursor_that_keeps_expiring_ends_in_a_failure() {
    let mut model = GraphModel::default();
    let mut restarts = 0;
    let effect = loop {
        let generation = model.begin_reload();
        issue(&mut model);
        match model.apply(generation, Err(expired())) {
            PageEffect::Restart => restarts += 1,
            other => break other,
        }
    };
    assert_eq!(restarts, RESTART_LIMIT);
    assert!(matches!(effect, PageEffect::Failed(_)));
    assert!(model.request().unwrap().is_none());
}

#[test]
fn a_page_that_keeps_being_superseded_leaves_a_pending_reload_and_no_error() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, PAGE_ROWS, true)));
    let generation = model.begin_reload();
    issue(&mut model);
    let superseded = || Error::JobCancelled {
        query_key: "gitvane:get_commit_index_status".to_owned(),
        sequence: 1,
        reason: "SupersededByNewerRequest".to_owned(),
        cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
    };
    let mut retries = 0;
    let effect = loop {
        match model.apply(generation, Err(superseded())) {
            PageEffect::Retry { .. } => {
                retries += 1;
                issue(&mut model);
            }
            other => break other,
        }
    };
    assert_eq!(retries, RESTART_LIMIT);
    assert_eq!(effect, PageEffect::Abandoned);
    assert!(model.reload_pending());
    assert!(!model.in_flight());
    assert_ne!(model.status(), GraphStatus::Failed);
    assert!(model.request().unwrap().is_none());
    model.begin_reload();
    assert!(!model.reload_pending());
}

fn loaded(count: usize) -> GraphModel {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    model.apply(generation, Ok(page(SNAPSHOT, 0, count, false)));
    model
}

#[test]
fn a_range_selects_every_commit_between_the_anchor_and_the_target() {
    let model = loaded(10);
    let range = model.range(&sha(6), &sha(3)).unwrap();
    assert_eq!(range, (3..=6).map(sha).collect::<Vec<_>>());
    assert!(model.range(&sha(3), &sha(99)).is_none());
    let mut selection = CommitSelection::default();
    selection.replace(&sha(6));
    selection.select_range(range.clone(), &sha(3));
    assert!(range.iter().all(|member| selection.contains(member)));
    assert!(!selection.contains(&sha(7)));
    assert_eq!(selection.compare_endpoints(), Some((sha(6).as_str(), sha(3).as_str())));
}

#[test]
fn an_active_query_keeps_paging_until_the_history_is_searched() {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    issue(&mut model);
    let rows = theme::COMMIT_PREFETCH_VIEWPORTS * VIEWPORT_ROWS + PAGE_ROWS;
    model.apply(generation, Ok(page(SNAPSHOT, 0, rows, true)));
    let far_from_the_end = 0;
    assert!(!model.wants_more(far_from_the_end, VIEWPORT_ROWS, "", false));
    assert!(!model.wants_more(far_from_the_end, VIEWPORT_ROWS, "   ", false));
    assert!(model.wants_more(far_from_the_end, VIEWPORT_ROWS, "commit 7", false));
    issue(&mut model);
    assert!(!model.wants_more(far_from_the_end, VIEWPORT_ROWS, "commit 7", false));
}

struct Fixture {
    tokio: tokio::runtime::Runtime,
    root: tempfile::TempDir,
    repository: PathBuf,
}

fn commit(directory: &Path, index: usize) {
    git(directory, &["commit", "--quiet", "--allow-empty", "-m", &format!("commit {index}")]);
}

impl Fixture {
    fn new(commits: usize) -> Self {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "--quiet", "repository"]);
        let repository = root.path().join("repository");
        (0..commits).for_each(|index| commit(&repository, index));
        Self { tokio: tokio::runtime::Runtime::new().unwrap(), root, repository }
    }

    fn open(&self, data_directory: &Path) -> (Arc<DashboardSession>, RepositoryRuntime, PathBuf) {
        let database = Arc::new(store::open_app_sql_store(data_directory).unwrap());
        let dashboard = crate::support::open_session(&self.tokio, database);
        let runtime = RepositoryRuntime::new(self.tokio.handle().clone(), Arc::clone(&dashboard));
        let canonical =
            self.tokio.block_on(dashboard.open_repository(self.repository.clone())).unwrap();
        (dashboard, runtime, canonical)
    }

    fn first_page(&self) -> shared_errors::Result<GraphPage> {
        let (_dashboard, runtime, canonical) = self.open(self.root.path());
        self.tokio.block_on(runtime.graph_page(
            canonical,
            PageRequest {
                generation: 0,
                cursor: None,
                limit: 500,
                pinned_sha: None,
                seed_filter: None,
            },
            None,
        ))
    }
}

#[test]
fn a_linked_worktree_branch_adds_its_commits_to_the_page() {
    let fixture = Fixture::new(3);
    let linked = fixture.root.path().join("linked");
    git(&fixture.repository, &["worktree", "add", "--quiet", "-b", "side", "../linked"]);
    commit(&linked, 3);
    git(&fixture.repository, &["worktree", "add", "--quiet", "--detach", "../detached", "HEAD~1"]);
    let page = fixture.first_page().unwrap();
    assert_eq!(page.nodes.len(), 4);
}

#[test]
fn a_linked_worktree_whose_directory_vanished_does_not_break_history() {
    let fixture = Fixture::new(3);
    let linked = fixture.root.path().join("linked");
    git(&fixture.repository, &["worktree", "add", "--quiet", "-b", "side", "../linked"]);
    std::fs::remove_dir_all(&linked).unwrap();
    assert!(!linked.exists());
    assert_eq!(fixture.first_page().unwrap().nodes.len(), 3);
}

#[test]
fn a_ref_to_a_missing_object_fails_typed_and_names_the_ref() {
    let fixture = Fixture::new(3);
    let ghost = fixture.repository.join(".git/refs/heads/ghost");
    std::fs::write(&ghost, format!("{}\n", "a".repeat(40))).unwrap();
    let error = fixture.first_page().unwrap_err();
    assert!(
        matches!(&error, Error::Git { detail, .. } if detail.contains("refs/heads/ghost")),
        "{error:?}"
    );
}

fn tree(path: &str, counts: ChangeCounts, current: bool) -> WorktreeRowView {
    WorktreeRowView {
        path: path.to_owned(),
        readout: WorktreeReadout::Counts(counts),
        current,
        head: Some(sha(0)),
        branch: Some(WIP_BRANCH.to_owned()),
    }
}

fn ref_of(name: &str, kind: RefKind, is_head: bool, upstream: bool, target: usize) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/{name}"),
        kind,
        remote_name: None,
        target_sha: sha(target),
        is_head,
        upstream: upstream.then(|| format!("origin/{name}")),
        upstream_gone: None,
        ahead: 0,
        behind: 0,
        conflicted: false,
    }
}

fn model_with_refs(refs: &[BranchRef]) -> GraphModel {
    let mut model = loaded(PAGE_ROWS);
    model.set_refs(refs, &HashSet::new(), None);
    model
}

fn worktree_of(path: &str, branch: &str) -> Worktree {
    Worktree { branch_name: Some(branch.to_owned()), ..support::bare_worktree(path) }
}

fn action_refs() -> [BranchRef; 5] {
    [
        ref_of("heads/main", RefKind::LocalBranch, true, true, 3),
        ref_of("heads/dev", RefKind::LocalBranch, false, true, 3),
        ref_of("heads/wt", RefKind::LocalBranch, false, true, 3),
        ref_of("remotes/origin/main", RefKind::RemoteBranch, false, false, 3),
        ref_of("tags/v1", RefKind::Tag, false, false, 3),
    ]
}

fn model_with_actions() -> GraphModel {
    let mut model = model_with_refs(&action_refs());
    let trees = [worktree_of("/trees/wt", "heads/wt"), worktree_of("/repo", "heads/main")];
    model.set_worktrees(Path::new("/repo"), &trees);
    model
}

#[test]
fn ref_actions_follow_kind_head_and_worktree_occupancy() {
    let model = model_with_actions();
    let rows = model.visible(0..PAGE_ROWS);
    let row = rows.iter().find(|(view, _)| *view.sha == sha(3)).unwrap().0.clone();
    let actions: Vec<(String, GraphRefAction)> =
        row.refs.iter().map(|entry| (entry.name.clone(), entry.action)).collect();
    assert_eq!(actions.len(), action_refs().len());
    assert_eq!(
        actions,
        vec![
            ("heads/main".to_owned(), GraphRefAction::None),
            ("remotes/origin/main".to_owned(), GraphRefAction::None),
            ("heads/dev".to_owned(), GraphRefAction::Switch),
            ("heads/wt".to_owned(), GraphRefAction::OpenWorktree),
            ("tags/v1".to_owned(), GraphRefAction::None),
        ]
    );
    let occupied: Vec<&str> =
        row.refs.iter().filter_map(|entry| entry.worktree.as_deref()).collect();
    assert_eq!(occupied, vec!["/repo", "/trees/wt"]);
}

#[test]
fn labels_of_one_commit_start_with_the_current_and_the_default_branch() {
    for (current, expected) in [
        (None, ["heads/main", "heads/alpha", "heads/feature"]),
        (Some("heads/feature"), ["heads/feature", "heads/main", "heads/alpha"]),
    ] {
        let refs = ["heads/alpha", "heads/feature", "heads/main"]
            .map(|name| ref_of(name, RefKind::LocalBranch, current == Some(name), false, 3));
        let names: Vec<String> =
            model_with_refs(&refs).refs_for(&sha(3)).into_iter().map(|entry| entry.name).collect();
        assert_eq!(names, expected);
    }
}

fn open_page(count: usize) -> GraphRows {
    let mut chain = page(SNAPSHOT, 0, count, false);
    chain.nodes[count - 1].parents = Vec::new();
    chain.layout[count - 1].edges = Vec::new();
    let mut rows = GraphRows::default();
    rows.append(chain, HUGE_HISTORY).unwrap();
    rows
}

#[test]
fn hovering_keeps_only_the_ancestors_and_descendants() {
    let rows = open_page(6);
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Both).unwrap(),
        HashSet::from([0, 1, 2, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Ancestors).unwrap(),
        HashSet::from([2, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Descendants).unwrap(),
        HashSet::from([0, 1, 2])
    );
    assert!(rows.lineage_rows(&sha(99), GraphHoverLineage::Both).is_none());
    let mut fork = page(SNAPSHOT, 0, 6, false);
    fork.nodes[1].parents = vec![sha(3)];
    fork.layout[1].edges[0].parent_sha = sha(3);
    fork.layout[1].edges[0].parent_row = 3;
    fork.nodes[5].parents = Vec::new();
    fork.layout[5].edges = Vec::new();
    let mut rows = GraphRows::default();
    rows.append(fork, HUGE_HISTORY).unwrap();
    assert_eq!(
        rows.lineage_rows(&sha(2), GraphHoverLineage::Both).unwrap(),
        HashSet::from([2, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(1), GraphHoverLineage::Both).unwrap(),
        HashSet::from([0, 1, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(1), GraphHoverLineage::Ancestors).unwrap(),
        HashSet::from([1, 3, 4, 5])
    );
    assert_eq!(
        rows.lineage_rows(&sha(1), GraphHoverLineage::Descendants).unwrap(),
        HashSet::from([0, 1])
    );
}

const EDGE_EPSILON: f32 = 0.01;
const EDGE_ROWS: usize = 4;

fn edge_rails(child_lane: usize, parent_lane: usize) -> Vec<RowRail> {
    let mut chain = page(SNAPSHOT, 0, EDGE_ROWS, false);
    chain.layout[0].lane = child_lane;
    chain.nodes[0].parents = vec![sha(EDGE_ROWS - 1)];
    chain.layout[0].edges = vec![GraphLayoutEdge {
        parent_sha: sha(EDGE_ROWS - 1),
        parent_lane,
        parent_row: EDGE_ROWS - 1,
    }];
    let mut rows = GraphRows::default();
    rows.append(chain, HUGE_HISTORY).unwrap();
    rows.rails(0..EDGE_ROWS)
}

fn child_segment(rail: &RowRail) -> RailSegment {
    let own: Vec<RailSegment> =
        rail.segments.iter().copied().filter(|segment| segment.child_row == 0).collect();
    assert_eq!(own.len(), 1);
    own[0]
}

#[test]
fn lane_changing_edges_meet_across_worktree_rows() {
    let height = theme::COMMIT_ROW_HEIGHT_PX;
    for (parent_row, anchors, unanchored) in [
        (EDGE_ROWS - 1, vec![], false),
        (EDGE_ROWS - 1, vec![1], false),
        (EDGE_ROWS - 1, vec![1, 1], false),
        (EDGE_ROWS - 1, vec![0], false),
        (EDGE_ROWS - 1, vec![3], false),
        (EDGE_ROWS - 1, vec![3, 3], false),
        (EDGE_ROWS - 1, vec![0, 3], false),
        (EDGE_ROWS - 1, vec![1, 2], true),
        (EDGE_ROWS - 1, vec![], true),
        (EDGE_ROWS + 5, vec![1], true),
        (HUGE_HISTORY / PAGE_ROWS, vec![1, 1], false),
    ] {
        let mut chain = page(SNAPSHOT, 0, EDGE_ROWS, false);
        chain.layout[0].lane = 1;
        chain.nodes[0].parents = vec![sha(parent_row)];
        chain.layout[0].edges =
            vec![GraphLayoutEdge { parent_sha: sha(parent_row), parent_lane: 0, parent_row }];
        let mut model = GraphModel::default();
        let generation = model.begin_reload();
        issue(&mut model);
        assert_eq!(model.apply(generation, Ok(chain)), PageEffect::Applied);
        let mut trees: Vec<_> = anchors
            .iter()
            .enumerate()
            .map(|(index, anchor)| {
                let mut worktree = tree(&format!("/trees/{index}"), ALL_COUNTS, false);
                worktree.head = Some(sha(*anchor));
                worktree
            })
            .collect();
        if unanchored {
            trees.push(unavailable_tree(SPARE));
        }
        model.set_wip(trees);
        let rows = model.rows(0..model.display_len());
        assert_eq!(rows.len(), EDGE_ROWS + anchors.len() + usize::from(unanchored));
        let child = model.display_index(&sha(0)).unwrap();
        let parent = parent_row
            + anchors.iter().filter(|anchor| **anchor <= parent_row).count()
            + usize::from(unanchored);
        let unchanged = edge_rails(1, 0);
        let mut previous: Option<(f32, f32)> = None;
        for (display, row) in rows.iter().enumerate() {
            let rail = match row {
                GraphRow::Commit(_, rail) | GraphRow::Wip { rail, .. } => rail,
            };
            let segments: Vec<_> = rail
                .segments
                .iter()
                .filter(|segment| segment.style == RailStyle::Committed && segment.child_row == 0)
                .collect();
            if display < child {
                assert_eq!(segments.len(), 0);
                continue;
            }
            assert_eq!(segments.len(), 1, "anchors {anchors:?}, display {display}");
            let points = rail.points(segments[0], height);
            assert_eq!(points.len(), theme::GRAPH_CURVE_STEPS + 1);
            if anchors.is_empty() && !unanchored {
                assert_eq!(
                    points,
                    edge_points(&child_segment(&unchanged[display]), display, height)
                );
            }
            let single = model.rows(display..display + 1);
            assert_eq!(single.len(), 1);
            let single_rail = match &single[0] {
                GraphRow::Commit(_, rail) | GraphRow::Wip { rail, .. } => rail,
            };
            assert_eq!(rail.segments, single_rail.segments);
            assert_eq!(points, single_rail.points(segments[0], height));
            let mapped = RailSegment { child_row: child, parent_row: parent, ..*segments[0] };
            assert_eq!(points, edge_points(&mapped, display, height));
            let hover =
                GraphHover::new(sha(0), 0, HashSet::from([0, parent_row]), GraphHoverLineage::Both);
            assert_eq!(Dimming::new(Some(hover), 0).edge(segments[0]), 1.0);
            let child_only =
                GraphHover::new(sha(0), 0, HashSet::from([0]), GraphHoverLineage::Both);
            assert_eq!(
                Dimming::new(Some(child_only), 0).edge(segments[0]),
                theme::GRAPH_HOVER_DIM_OPACITY
            );
            let entry = points[0];
            if let Some((x, y)) = previous {
                assert!((entry.0 - x).abs() < EDGE_EPSILON);
                assert!((entry.1 + height - y).abs() < EDGE_EPSILON);
                assert!(entry.1.abs() < EDGE_EPSILON);
            } else {
                assert_eq!(entry, (lane_x(1), height * 0.5));
            }
            let exit = *points.last().unwrap();
            if display == parent {
                assert!((exit.0 - lane_x(0)).abs() < EDGE_EPSILON);
                assert!((exit.1 - height * 0.5).abs() < EDGE_EPSILON);
            } else {
                assert!((exit.1 - height).abs() < EDGE_EPSILON);
            }
            previous = Some(exit);
        }
        assert!(previous.is_some());
    }
}

const WIP_BRANCH: &str = "main";
const CHECKOUT: &str = "/work/checkout";
const LINKED: &str = "/work/linked";
const SPARE: &str = "/work/spare";
const ALL_COUNTS: ChangeCounts = ChangeCounts { conflicted: 1, modified: 2, added: 3, deleted: 4 };
const CLEAN: ChangeCounts = ChangeCounts { conflicted: 0, modified: 0, added: 0, deleted: 0 };

#[test]
fn an_unavailable_worktree_is_left_out_of_the_graph_and_gets_no_status_read() {
    let mut gone = worktree_of(SPARE, "heads/spare");
    gone.unavailable_reason = Some(WorktreeUnavailableReason::Missing);
    let listing = [worktree_of(CHECKOUT, "heads/main"), worktree_of(LINKED, "heads/linked"), gone];
    let targets = worktree_status_targets(Path::new(CHECKOUT), &listing);
    assert_eq!(targets, vec![LINKED.to_owned()]);
    let loaded =
        std::collections::BTreeMap::from([(LINKED.to_owned(), WorktreeReadout::Counts(CLEAN))]);
    let rows = worktree_rows(Path::new(CHECKOUT), Some(ALL_COUNTS), &listing, &loaded);
    let paths: Vec<&str> = rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(paths, vec![CHECKOUT, LINKED]);
}

fn unavailable_tree(path: &str) -> WorktreeRowView {
    WorktreeRowView {
        path: path.to_owned(),
        readout: WorktreeReadout::Unavailable(None),
        current: false,
        head: None,
        branch: None,
    }
}

#[test]
fn branch_colors_reach_unlabelled_shared_history_with_visible_owners() {
    let branches = [
        ref_of("heads/alpha", RefKind::LocalBranch, false, false, 0),
        ref_of("heads/bravo", RefKind::LocalBranch, false, false, 2),
        ref_of("heads/develop", RefKind::LocalBranch, false, false, 5),
    ];
    let mut snapshot = page(SNAPSHOT, 0, 7, false);
    snapshot.nodes[1].parents[0] = sha(3);
    snapshot.layout[1].edges[0].parent_sha = sha(3);
    snapshot.layout[1].edges[0].parent_row = 3;
    snapshot.layout[2].lane = 1;
    let mut model = GraphModel::default();
    model.set_refs(&branches, &HashSet::new(), Some("develop"));
    let generation = model.begin_reload();
    issue(&mut model);
    assert_eq!(model.apply(generation, Ok(snapshot)), PageEffect::Applied);
    let alpha = theme::branch_color_index("alpha", Some("develop"));
    let bravo = theme::branch_color_index("bravo", Some("develop"));
    assert_ne!(alpha, bravo);
    for filtered in [false, true, false] {
        model.set_seed_filter(filtered.then(|| shared_types::GraphSeedFilter {
            hidden_refs: vec![branches[0].full_name.clone()],
            solo_ref: None,
        }));
        let rows = model.rows(0..model.len());
        assert!(rows.len() > branches.len());
        let owner = if filtered { bravo } else { alpha };
        let tip = if filtered { 0 } else { alpha };
        let expected = [tip, tip, bravo, owner, owner, 0, 0];
        assert_eq!(rows.len(), expected.len());
        for (row, index) in rows.iter().zip(expected) {
            let GraphRow::Commit(_, rail) = row else { panic!("unexpected worktree row") };
            assert_eq!(rail.node_color(), theme::GRAPH_LANE_COLORS[index]);
            for segment in rail
                .segments
                .iter()
                .filter(|edge| edge.from == RailLevel::Center && edge.to == RailLevel::Bottom)
            {
                let start = rail.points(segment, theme::COMMIT_ROW_HEIGHT_PX)[0].0;
                assert_eq!(start, lane_x(segment.from_lane));
            }
        }
    }
}
