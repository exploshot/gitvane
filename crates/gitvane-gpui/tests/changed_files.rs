use std::collections::HashSet;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    CHANGED_FILE_STATS_SELECTOR, CHANGED_FILE_STATUS_SELECTOR, DETAIL_FILES_EYEBROW_SELECTOR,
    DETAIL_SUMMARY_SELECTOR, DETAIL_TOOLBAR_SELECTOR, detail_file_selector,
};
use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, FileEntry, FileStats, LineCounts, SplitLayout,
    SplitSide, StatusCode,
};
use gitvane_gpui::molecules::{changed_file_row, file_row_fill, file_stat_cells};
use gitvane_gpui::organisms::{CommitDetail, DetailActions, commit_detail};
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{
    Context, IntoElement, Render, ScrollHandle, SharedString, TestAppContext, VisualTestContext,
    Window, div, px,
};
use shared_types::{CommitNode, DiffFileStats, DiffFileStatus, DiffFileSummary, Signature};

mod support;

const ROW_WIDTH_PX: f32 = 400.0;
const ROW_HEIGHT_PX: f32 = 24.0;
const TIMESTAMP: i64 = 1_700_000_000;
const REVISION: &str = "1000000000000000000000000000000000000000";
const ALL_STATUSES: [StatusCode; 7] = [
    StatusCode::Added,
    StatusCode::Modified,
    StatusCode::Deleted,
    StatusCode::Renamed,
    StatusCode::Copied,
    StatusCode::Untracked,
    StatusCode::Conflicted,
];

fn node() -> CommitNode {
    let signature = Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: TIMESTAMP,
        offset_minutes: 0,
    };
    CommitNode {
        sha: REVISION.to_owned(),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: "commit".to_owned(),
        body: None,
    }
}

fn ready_detail(paths: &[&str]) -> (DetailModel, u64) {
    let mut detail = DetailModel::default();
    let generation = detail.begin(CommitHeader::new(&node(), TIMESTAMP));
    let files = paths
        .iter()
        .map(|path| DiffFileSummary {
            old_path: Some((*path).to_owned()),
            new_path: Some((*path).to_owned()),
            status: DiffFileStatus::Modified,
            identity: None,
        })
        .collect();
    assert_eq!(detail.apply(generation, Ok(files)), DetailEffect::Applied);
    (detail, generation)
}

fn ready_stat(path: &str, additions: u32, deletions: u32, binary: bool) -> DiffFileStats {
    DiffFileStats::Ready {
        path: path.to_owned(),
        additions,
        deletions,
        binary,
        old_bytes: 0,
        new_bytes: 0,
    }
}

struct Host {
    detail: DetailModel,
    scroll: ScrollHandle,
    inspection_scroll: ScrollHandle,
    layout: SplitLayout,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let actions = DetailActions {
            on_file: Rc::new(|_, _| {}),
            on_file_context: Rc::new(|_, _, _| {}),
            on_intent: Rc::new(|_, _| {}),
            on_issue: Rc::new(|_, _, _| {}),
            on_issue_hover: Rc::new(|_, _, _, _| {}),
        };
        commit_detail(
            &CommitDetail {
                model: &self.detail,
                scroll: &self.scroll,
                inspection_scroll: &self.inspection_scroll,
                layout: &self.layout,
                issue_binding: ReferenceBinding::default(),
                preview: None,
            },
            &actions,
        )
    }
}

fn mount(cx: &mut TestAppContext, detail: DetailModel) -> &mut VisualTestContext {
    let host = Host {
        detail,
        scroll: ScrollHandle::new(),
        inspection_scroll: ScrollHandle::new(),
        layout: SplitLayout::new(SplitSide::Inspector),
    };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}

#[test]
fn status_codes_have_distinct_letters_and_labels() {
    let letters: HashSet<&str> = ALL_STATUSES.iter().map(|code| code.letter()).collect();
    let labels: HashSet<&str> = ALL_STATUSES.iter().map(|code| code.label()).collect();
    assert_eq!(letters.len(), ALL_STATUSES.len());
    assert_eq!(labels.len(), ALL_STATUSES.len());
    assert_eq!(StatusCode::Modified.letter(), "M");
    assert_eq!(StatusCode::Conflicted.letter(), "!");
}

#[test]
fn diff_statuses_map_to_status_codes() {
    let cases = [
        (DiffFileStatus::Added, StatusCode::Added),
        (DiffFileStatus::Modified, StatusCode::Modified),
        (DiffFileStatus::Deleted, StatusCode::Deleted),
        (DiffFileStatus::Renamed, StatusCode::Renamed),
        (DiffFileStatus::Copied, StatusCode::Copied),
    ];
    let mapped: HashSet<&str> = cases.iter().map(|(_, code)| code.letter()).collect();
    assert_eq!(mapped.len(), cases.len());
    for (status, code) in cases {
        assert_eq!(StatusCode::from(status), code);
    }
}

#[test]
fn totals_sum_ready_files_and_count_binary_as_zero() {
    let paths = ["a.rs", "b.rs", "c.bin"];
    let (mut detail, generation) = ready_detail(&paths);
    assert_eq!(detail.totals(), None);
    let stats = vec![
        ready_stat("a.rs", 7, 3, false),
        ready_stat("b.rs", 2, 1, false),
        ready_stat("c.bin", 0, 0, true),
    ];
    assert_eq!(detail.apply_stats(generation, Ok(stats)), DetailEffect::Applied);
    let files: Vec<FileStats> =
        (0..paths.len()).map(|index| detail.file(index).unwrap().stats).collect();
    assert_eq!(files.len(), paths.len());
    assert_eq!(files[2], FileStats::Binary);
    assert_eq!(detail.totals(), Some(LineCounts { additions: 9, deletions: 4 }));
}

#[test]
fn totals_are_absent_while_any_file_is_pending_or_unavailable() {
    let paths = ["a.rs", "b.rs"];
    let (mut detail, generation) = ready_detail(&paths);
    let stats = vec![
        ready_stat("a.rs", 1, 1, false),
        DiffFileStats::Unavailable { path: "b.rs".to_owned(), reason: "gone".to_owned() },
    ];
    assert_eq!(detail.apply_stats(generation, Ok(stats)), DetailEffect::Applied);
    assert_eq!(detail.len(), paths.len());
    assert_eq!(detail.totals(), None);
}

#[test]
fn file_count_copy_is_singular_or_plural() {
    let cases = [(0, "0 files changed"), (1, "1 file changed"), (2, "2 files changed")];
    let distinct: HashSet<String> =
        cases.iter().map(|(count, _)| copy::detail_files(*count)).collect();
    assert_eq!(distinct.len(), cases.len());
    for (count, expected) in cases {
        assert_eq!(copy::detail_files(count), expected);
    }
}

#[test]
fn files_section_stacks_eyebrow_summary_toolbar_then_rows() {
    let paths = ["a.rs", "b.rs"];
    let (mut detail, generation) = ready_detail(&paths);
    let stats = vec![ready_stat("a.rs", 4, 0, false), ready_stat("b.rs", 0, 2, false)];
    assert_eq!(detail.apply_stats(generation, Ok(stats)), DetailEffect::Applied);
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx, detail);
    let sections: Vec<_> = [
        DETAIL_FILES_EYEBROW_SELECTOR.to_owned(),
        DETAIL_SUMMARY_SELECTOR.to_owned(),
        DETAIL_TOOLBAR_SELECTOR.to_owned(),
        detail_file_selector(0),
        detail_file_selector(1),
    ]
    .into_iter()
    .map(|selector| support::bounds(window, selector.clone()).map(|found| (selector, found)))
    .collect();
    assert_eq!(sections.iter().flatten().count(), sections.len());
    let tops: Vec<_> = sections.iter().flatten().map(|(_, found)| found.origin.y).collect();
    assert!(tops.windows(2).all(|pair| pair[0] < pair[1]), "{tops:?}");
}

#[test]
fn summary_row_is_absent_for_a_commit_without_files() {
    let (detail, _) = ready_detail(&[]);
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx, detail);
    assert!(support::bounds(window, DETAIL_FILES_EYEBROW_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, DETAIL_SUMMARY_SELECTOR.to_owned()).is_none());
}

struct RowHost {
    entry: FileEntry,
    selected: bool,
}

impl Render for RowHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(ROW_WIDTH_PX)).h(px(ROW_HEIGHT_PX)).child(changed_file_row(
            "row",
            self.entry.title.clone(),
            0,
            &self.entry,
            self.selected,
            None,
            |_, _, _| {},
        ))
    }
}

fn mount_row(cx: &mut TestAppContext, stats: FileStats, selected: bool) -> &mut VisualTestContext {
    let host = RowHost {
        entry: FileEntry {
            title: SharedString::from("a.rs"),
            path: SharedString::from("a.rs"),
            status: StatusCode::Modified,
            stats,
            stats_reason: None,
        },
        selected,
    };
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}

#[test]
fn rows_render_a_status_cell_and_a_stats_cell_per_stat_state() {
    let counts = LineCounts { additions: 7, deletions: 3 };
    let states =
        [FileStats::Pending, FileStats::Ready(counts), FileStats::Binary, FileStats::Unavailable];
    let mut rendered = 0;
    for stats in states {
        let mut cx = TestAppContext::single();
        let window = mount_row(&mut cx, stats, false);
        assert!(support::bounds(window, CHANGED_FILE_STATUS_SELECTOR.to_owned()).is_some());
        assert!(support::bounds(window, CHANGED_FILE_STATS_SELECTOR.to_owned()).is_some());
        rendered += 1;
    }
    assert_eq!(rendered, states.len());
}

#[test]
fn rows_without_stats_render_no_stats_cell() {
    let mut cx = TestAppContext::single();
    let window = mount_row(&mut cx, FileStats::Absent, false);
    assert!(support::bounds(window, CHANGED_FILE_STATUS_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, CHANGED_FILE_STATS_SELECTOR.to_owned()).is_none());
}

#[test]
fn stat_cells_carry_the_vue_text_and_tones() {
    let palette = theme::palette();
    let counts = LineCounts { additions: 7, deletions: 3 };
    assert_eq!(
        file_stat_cells(FileStats::Ready(counts)),
        vec![(copy::stat_additions(7), palette.success), (copy::stat_deletions(3), palette.danger),]
    );
    assert_eq!(
        file_stat_cells(FileStats::Binary),
        vec![(copy::STATS_BINARY.to_owned(), palette.text_muted)]
    );
    assert_eq!(
        file_stat_cells(FileStats::Pending),
        vec![(copy::STATS_PENDING.to_owned(), palette.text_muted)]
    );
    assert_eq!(
        file_stat_cells(FileStats::Unavailable),
        vec![(copy::STATS_UNAVAILABLE.to_owned(), palette.text_muted)]
    );
    assert!(file_stat_cells(FileStats::Absent).is_empty());
}

#[test]
fn selected_rows_fill_with_the_accent_background() {
    assert_eq!(file_row_fill(true), Some(theme::palette().accent_bg));
    assert_eq!(file_row_fill(false), None);
}
