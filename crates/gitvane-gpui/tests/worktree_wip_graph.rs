use std::fs;
use std::path::PathBuf;

use gitvane_gpui::element_ids::uncommitted_branch_selector;
use gitvane_gpui::model::{GraphRow, WorktreeRowView};
use gitvane_gpui::views::AppShell;
use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;
use workspace_runtime::graph_rows::RailLevel;

use crate::git_fixture;
use crate::repository_mount;
use crate::support;

use git_fixture::git;

const TRACKED: &str = "alpha.txt";
const LINKED_DIRECTORY: &str = "linked";
const LINKED_BRANCH: &str = "linked";
const WINDOW_ROWS: usize = 64;
const EXPECTED_WIP_ROWS: usize = 2;

struct Fixture {
    root: tempfile::TempDir,
    main: PathBuf,
    linked: PathBuf,
    main_branch: String,
    tokio: Runtime,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("directory");
    let base = root.path().canonicalize().expect("canonical root");
    let main = repository_mount::init_repository(&base);
    let file = [(TRACKED.to_owned(), "one\n".to_owned())];
    repository_mount::commit_files(&main, &file, "first");
    let second = [(TRACKED.to_owned(), "one\ntwo\n".to_owned())];
    repository_mount::commit_files(&main, &second, "second");
    let linked = base.join(LINKED_DIRECTORY);
    git(
        &main,
        &["worktree", "add", "--quiet", "-b", LINKED_BRANCH, &linked.to_string_lossy(), "HEAD~1"],
    );
    fs::write(main.join(TRACKED), "main edit\n").expect("main edit");
    fs::write(linked.join(TRACKED), "linked edit\n").expect("linked edit");
    let main_branch = git(&main, &["rev-parse", "--abbrev-ref", "HEAD"]);
    Fixture { root, main, linked, main_branch, tokio: Runtime::new().expect("tokio runtime") }
}

fn wip_rows(window: &mut VisualTestContext, shell: &Entity<AppShell>) -> Vec<GraphRow> {
    shell
        .read_with(&*window, |shell, cx| {
            shell.repository_view().map(|view| view.read(cx).graph_display_rows(0..WINDOW_ROWS))
        })
        .expect("repository view")
}

fn wip_of<'a>(rows: &'a [GraphRow], path: &str) -> Option<(usize, &'a GraphRow)> {
    rows.iter()
        .enumerate()
        .find(|(_, row)| matches!(row, GraphRow::Wip { worktree, .. } if worktree.path == path))
}

fn mounted_rows<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Vec<GraphRow>, &'a mut VisualTestContext) {
    let (shell, _, window) = repository_mount::mount(cx, &fixture.tokio, fixture.root.path());
    repository_mount::wait_until(
        window,
        "both worktree WIP rows never joined the graph",
        |window| {
            wip_rows(window, &shell)
                .iter()
                .filter(|row| matches!(row, GraphRow::Wip { .. }))
                .count()
                == EXPECTED_WIP_ROWS
        },
    );
    (wip_rows(window, &shell), window)
}

struct Placed<'a> {
    worktree: &'a WorktreeRowView,
    node_lane: usize,
    segments: Vec<(RailLevel, usize)>,
    head_lane: usize,
    below_head: Option<String>,
    head_index: usize,
}

fn placed<'a>(rows: &'a [GraphRow], path: &str) -> Placed<'a> {
    let (position, row) = wip_of(rows, path).expect("a WIP row for the worktree");
    let GraphRow::Wip { worktree, rail, anchor } = row else {
        unreachable!("wip_of matches only WIP rows")
    };
    let head = worktree.head.clone().expect("a head commit");
    let head_row = rows
        .iter()
        .find_map(|row| match row {
            GraphRow::Commit(view, rail) if *view.sha == *head => Some((view, rail)),
            _ => None,
        })
        .expect("the head commit row in the window");
    let below = rows.get(position + 1).and_then(|row| match row {
        GraphRow::Commit(view, _) => Some(view.sha.to_string()),
        GraphRow::Wip { .. } => None,
    });
    Placed {
        worktree,
        node_lane: rail.node_lane,
        segments: rail
            .segments
            .iter()
            .filter(|segment| Some(segment.parent_row) == *anchor)
            .map(|segment| (segment.to, segment.parent_row))
            .collect(),
        head_lane: head_row.1.node_lane,
        below_head: below,
        head_index: head_row.0.index,
    }
}

fn assert_joined_to_head(rows: &[GraphRow], path: &str) {
    let wip = placed(rows, path);
    assert_eq!(wip.node_lane, wip.head_lane, "the WIP node sits on the head commit lane");
    assert!(
        wip.segments
            .iter()
            .any(|(level, parent)| *level == RailLevel::Bottom && *parent == wip.head_index),
        "the WIP row has an edge down to its head commit"
    );
    assert_eq!(
        wip.below_head.as_deref(),
        wip.worktree.head.as_deref(),
        "the head commit row follows its WIP row"
    );
}

#[test]
fn the_current_workspace_wip_row_has_a_node_on_the_head_lane_and_an_edge_to_it() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (rows, _) = mounted_rows(&fixture, &mut cx);
    let population = rows.iter().filter(|row| matches!(row, GraphRow::Wip { .. })).count();
    assert_eq!(population, EXPECTED_WIP_ROWS);
    assert_joined_to_head(&rows, &fixture.main.to_string_lossy());
}

#[test]
fn a_linked_worktree_wip_row_has_a_node_on_its_own_head_lane_and_an_edge_to_it() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (rows, _) = mounted_rows(&fixture, &mut cx);
    let linked = placed(&rows, &fixture.linked.to_string_lossy());
    let main = placed(&rows, &fixture.main.to_string_lossy());
    assert_ne!(linked.worktree.head, main.worktree.head, "the worktrees sit on different commits");
    assert_joined_to_head(&rows, &fixture.linked.to_string_lossy());
}

#[test]
fn the_current_workspace_wip_row_shows_its_branch_label() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (rows, window) = mounted_rows(&fixture, &mut cx);
    let path = fixture.main.to_string_lossy().into_owned();
    assert_eq!(placed(&rows, &path).worktree.branch.as_deref(), Some(fixture.main_branch.as_str()));
    repository_mount::wait_until(
        window,
        "the current workspace branch label never showed",
        |window| support::bounds(window, uncommitted_branch_selector(&path)).is_some(),
    );
}

#[test]
fn a_linked_worktree_wip_row_shows_its_own_branch_label() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (rows, window) = mounted_rows(&fixture, &mut cx);
    let path = fixture.linked.to_string_lossy().into_owned();
    assert_eq!(placed(&rows, &path).worktree.branch.as_deref(), Some(LINKED_BRANCH));
    repository_mount::wait_until(
        window,
        "the linked worktree branch label never showed",
        |window| support::bounds(window, uncommitted_branch_selector(&path)).is_some(),
    );
}

#[test]
fn a_detached_worktree_wip_row_keeps_its_node_and_edge_without_a_branch_label() {
    let fixture = fixture();
    git(&fixture.linked, &["checkout", "--quiet", "--detach"]);
    let mut cx = TestAppContext::single();
    let (rows, window) = mounted_rows(&fixture, &mut cx);
    let path = fixture.linked.to_string_lossy().into_owned();
    assert_eq!(placed(&rows, &path).worktree.branch, None);
    assert_joined_to_head(&rows, &path);
    repository_mount::wait_until(window, "the main branch label never showed", |window| {
        support::bounds(window, uncommitted_branch_selector(&fixture.main.to_string_lossy()))
            .is_some()
    });
    assert!(support::bounds(window, uncommitted_branch_selector(&path)).is_none());
}

#[test]
fn a_wip_row_yields_its_head_commit_as_the_scroll_anchor() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let (shell, _, window) = repository_mount::mount(&mut cx, &fixture.tokio, fixture.root.path());
    repository_mount::wait_until(window, "the WIP rows never joined the graph", |window| {
        wip_rows(window, &shell).iter().filter(|row| matches!(row, GraphRow::Wip { .. })).count()
            == EXPECTED_WIP_ROWS
    });
    let rows = wip_rows(window, &shell);
    let anchored: Vec<(usize, Option<String>)> = rows
        .iter()
        .enumerate()
        .filter_map(|(position, row)| match row {
            GraphRow::Wip { worktree, .. } => Some((position, worktree.head.clone())),
            GraphRow::Commit(..) => None,
        })
        .collect();
    assert_eq!(anchored.len(), EXPECTED_WIP_ROWS);
    for (position, head) in anchored {
        let anchor = shell.read_with(&*window, |shell, cx| {
            shell.repository_view().and_then(|view| view.read(cx).graph_anchor_sha_at(position))
        });
        assert_eq!(anchor, head);
    }
}
