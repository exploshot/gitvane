use std::collections::HashSet;
use std::rc::Rc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    DETAIL_FILES_EYEBROW_SELECTOR, DETAIL_SUMMARY_SELECTOR, DETAIL_TOOLBAR_SELECTOR,
    detail_file_selector,
};
use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, FileStats, LineCounts, SplitLayout, SplitSide,
    StatusCode,
};
use gitvane_gpui::organisms::{CommitDetail, DetailActions, commit_detail};
use gitvane_gpui::theme;
use gpui::{
    AppContext, Context, IntoElement, Render, ScrollHandle, TestAppContext, VisualTestContext,
    Window,
};
use shared_types::{CommitNode, DiffFileStats, DiffFileStatus, DiffFileSummary, Signature};

mod support;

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
        let actions = DetailActions { on_file: Rc::new(|_, _| {}), on_intent: Rc::new(|_, _| {}) };
        commit_detail(
            &CommitDetail {
                model: &self.detail,
                scroll: &self.scroll,
                inspection_scroll: &self.inspection_scroll,
                layout: &self.layout,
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

#[test]
fn stat_bar_cells_match_the_vue_geometry() {
    assert_eq!(theme::STAT_BAR_CELLS, 5);
    assert_eq!((theme::STAT_CELL_WIDTH_PX, theme::STAT_CELL_HEIGHT_PX), (11.0, 8.0));
    assert_eq!(theme::STATUS_CODE_WIDTH_PX, 15.0);
}
