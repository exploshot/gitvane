use std::collections::HashSet;
use std::path::PathBuf;

use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, DetailStatus, FileInspection, FileStats,
    InspectionEffect, InspectionMode, InspectionStatus, LineCounts, StatsTruncation, Unavailable,
};
use gitvane_gpui::theme;
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFileStats, DiffFileStatus, DiffFileSummary, FileBlame, FileBlameLine,
    FileHistoryEntry, RepositoryUnavailableReason, Signature,
};

const AUTHOR: &str = "Ada";
const PATH: &str = "src/lib.rs";
const REVISION: &str = "abc123";
const HISTORY_ENTRIES: usize = 3;
const BLAME_LINES: usize = 4;
const TIMESTAMP: i64 = 1_700_000_000;
const OFFSET_MINUTES: i32 = 330;

fn history(count: usize) -> Vec<FileHistoryEntry> {
    (0..count)
        .map(|index| FileHistoryEntry {
            sha: format!("{:x}{:039}", index + 1, 0),
            path: PATH.to_owned(),
            previous_path: None,
            parent_sha: None,
            summary: format!("change {index}"),
            author: AUTHOR.to_owned(),
            timestamp: TIMESTAMP,
            offset_minutes: if index == 0 { 0 } else { OFFSET_MINUTES },
        })
        .collect()
}

fn blame(count: usize) -> FileBlame {
    FileBlame {
        revision: REVISION.to_owned(),
        path: PATH.to_owned(),
        lines: (0..count)
            .map(|index| FileBlameLine {
                number: index + 1,
                content: format!("line {index}"),
                sha: format!("{:x}{:039}", index + 1, 0),
                original_path: PATH.to_owned(),
                original_line: index + 1,
                author: AUTHOR.to_owned(),
                timestamp: TIMESTAMP,
                offset_minutes: OFFSET_MINUTES,
                summary: format!("change {index}"),
                parent_sha: (index % 2 == 0).then(|| format!("{:x}{:039}", index + 9, 0)),
                parent_path: (index % 2 == 0).then(|| PATH.to_owned()),
            })
            .collect(),
    }
}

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
            similarity: None,
            identity: None,
        })
        .collect();
    assert_eq!(detail.apply(generation, Ok(files)), DetailEffect::Applied);
    (detail, generation)
}

fn ready_stat(path: &str, additions: u32, deletions: u32) -> DiffFileStats {
    DiffFileStats::Ready {
        path: path.to_owned(),
        additions,
        deletions,
        binary: false,
        old_bytes: 0,
        new_bytes: 0,
    }
}

#[test]
fn history_read_becomes_one_row_per_entry() {
    let mut detail = ready_detail(&[PATH]).0;
    let request = detail.inspection_mut().begin(
        InspectionMode::History,
        PATH.to_owned(),
        REVISION.to_owned(),
    );
    assert_eq!(detail.inspection().status(), InspectionStatus::Loading);
    let outcome = Ok(FileInspection::History(history(HISTORY_ENTRIES)));
    assert_eq!(
        detail.inspection_mut().apply(request.generation, outcome),
        InspectionEffect::Applied
    );
    let inspection = detail.inspection();
    assert_eq!(inspection.len(), HISTORY_ENTRIES);
    let window = inspection.visible(0..HISTORY_ENTRIES + 1);
    assert_eq!(window.len(), HISTORY_ENTRIES);
    for row in window {
        assert_eq!(row.short.len(), theme::SHORT_SHA_LEN);
        assert!(row.number.is_none() && row.content.is_none() && row.before.is_none());
    }
}

#[test]
fn blame_read_numbers_lines_and_links_the_previous_revision() {
    let mut detail = ready_detail(&[PATH]).0;
    let request =
        detail.inspection_mut().begin(InspectionMode::Blame, PATH.to_owned(), REVISION.to_owned());
    let outcome = Ok(FileInspection::Blame(blame(BLAME_LINES)));
    assert_eq!(
        detail.inspection_mut().apply(request.generation, outcome),
        InspectionEffect::Applied
    );
    let inspection = detail.inspection();
    assert_eq!(inspection.len(), BLAME_LINES);
    let rows = inspection.visible(0..BLAME_LINES);
    assert_eq!(rows.len(), BLAME_LINES);
    let numbers: Vec<&str> =
        rows.iter().filter_map(|row| row.number.as_ref().map(|number| number.as_ref())).collect();
    assert_eq!(numbers, ["1", "2", "3", "4"]);
    let with_before = rows.iter().filter(|row| row.before.is_some()).count();
    assert_eq!(with_before, BLAME_LINES / 2);
}

#[test]
fn a_stale_inspection_is_discarded_and_close_resets() {
    let mut detail = ready_detail(&[PATH]).0;
    let first = detail.inspection_mut().begin(
        InspectionMode::History,
        PATH.to_owned(),
        REVISION.to_owned(),
    );
    let second =
        detail.inspection_mut().begin(InspectionMode::Blame, PATH.to_owned(), REVISION.to_owned());
    assert_ne!(first.generation, second.generation);
    let stale = detail
        .inspection_mut()
        .apply(first.generation, Ok(FileInspection::History(history(HISTORY_ENTRIES))));
    assert_eq!(stale, InspectionEffect::Stale);
    assert_eq!(detail.inspection().status(), InspectionStatus::Loading);
    detail.inspection_mut().close();
    assert_eq!(detail.inspection().status(), InspectionStatus::Closed);
    assert!(detail.inspection().mode().is_none());
    assert_eq!(detail.inspection().len(), 0);
}

#[test]
fn a_vanished_repository_is_a_typed_unavailable_state() {
    let mut detail = ready_detail(&[PATH]).0;
    let request = detail.inspection_mut().begin(
        InspectionMode::History,
        PATH.to_owned(),
        REVISION.to_owned(),
    );
    let effect = detail
        .inspection_mut()
        .apply(request.generation, Err(Error::RepositoryNotFound { path: PathBuf::from("gone") }));
    assert_eq!(effect, InspectionEffect::Unavailable);
    assert_eq!(
        detail.inspection().status(),
        InspectionStatus::Unavailable(Unavailable::Repository(
            RepositoryUnavailableReason::Missing
        ))
    );
    let request =
        detail.inspection_mut().begin(InspectionMode::Blame, PATH.to_owned(), REVISION.to_owned());
    let failed = detail
        .inspection_mut()
        .apply(request.generation, Err(Error::Ipc { detail: "closed".to_owned() }));
    assert!(matches!(failed, InspectionEffect::Failed(_)));
    assert_eq!(detail.inspection().status(), InspectionStatus::Failed);
}

#[test]
fn stat_cells_follow_the_addition_share_and_always_fill_the_bar() {
    let cases = [
        (0, 0, 0, 0),
        (10, 0, theme::STAT_BAR_CELLS, 0),
        (0, 10, 0, theme::STAT_BAR_CELLS),
        (5, 5, 3, 2),
        (1, 1000, 1, theme::STAT_BAR_CELLS - 1),
        (1000, 1, theme::STAT_BAR_CELLS - 1, 1),
    ];
    let shapes: HashSet<(bool, bool)> =
        cases.iter().map(|(additions, deletions, ..)| (*additions > 0, *deletions > 0)).collect();
    assert_eq!(shapes.len(), 4);
    for (additions, deletions, expected_additions, expected_deletions) in cases {
        let cells = LineCounts { additions, deletions }.cells();
        assert_eq!(
            (cells.additions, cells.deletions),
            (expected_additions, expected_deletions),
            "{additions}/{deletions}"
        );
    }
}

#[test]
fn diff_stats_join_files_by_path_and_type_unavailable_and_truncated_entries() {
    let paths = ["a.rs", "b.rs", "c.rs"];
    let (mut detail, generation) = ready_detail(&paths);
    assert_eq!(detail.len(), paths.len());
    let stats = vec![
        ready_stat("a.rs", 7, 3),
        DiffFileStats::Unavailable { path: "b.rs".to_owned(), reason: "binary".to_owned() },
        DiffFileStats::Truncated { shown: 2, total: 3 },
    ];
    assert_eq!(detail.apply_stats(generation, Ok(stats)), DetailEffect::Applied);
    let rows: Vec<FileStats> =
        (0..paths.len()).map(|index| detail.file(index).unwrap().stats).collect();
    assert_eq!(rows.len(), detail.len());
    assert_eq!(
        rows,
        [
            FileStats::Ready(LineCounts { additions: 7, deletions: 3 }),
            FileStats::Unavailable,
            FileStats::Pending
        ]
    );
    assert_eq!(detail.truncation(), Some(StatsTruncation { shown: 2, total: 3 }));
    assert_eq!(detail.apply_stats(generation + 1, Ok(Vec::new())), DetailEffect::Stale);
    assert!(matches!(
        detail.apply_stats(generation, Err(Error::Validation { reason: "broken".to_owned() })),
        DetailEffect::Failed(_)
    ));
}

#[test]
fn stats_of_a_superseded_commit_are_stale_after_a_second_begin() {
    let (mut detail, first) = ready_detail(&["a.rs"]);
    let second = detail.begin(CommitHeader::new(&node(), TIMESTAMP));
    assert_ne!(first, second);
    let outcome = Ok(vec![ready_stat("a.rs", 1, 1)]);
    assert_eq!(detail.apply_stats(first, outcome), DetailEffect::Stale);
    assert_eq!(detail.apply_stats(second, Ok(Vec::new())), DetailEffect::Stale);
    assert_eq!(detail.len(), 0);
    assert!(detail.truncation().is_none());
}

#[test]
fn a_new_commit_closes_an_open_inspection() {
    let (mut detail, _) = ready_detail(&[PATH]);
    detail.inspection_mut().begin(InspectionMode::History, PATH.to_owned(), REVISION.to_owned());
    assert_eq!(detail.inspection().status(), InspectionStatus::Loading);
    detail.begin(CommitHeader::new(&node(), TIMESTAMP));
    assert_eq!(detail.inspection().status(), InspectionStatus::Closed);
    assert!(detail.inspection().mode().is_none());
}

#[test]
fn history_dates_follow_each_commit_offset() {
    let mut detail = ready_detail(&[PATH]).0;
    let request = detail.inspection_mut().begin(
        InspectionMode::History,
        PATH.to_owned(),
        REVISION.to_owned(),
    );
    let outcome = Ok(FileInspection::History(history(2)));
    detail.inspection_mut().apply(request.generation, outcome);
    let rows = detail.inspection().visible(0..2);
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].date, rows[1].date);
}

#[test]
fn navigating_outside_the_loaded_window_keeps_the_inspection_open() {
    let mut detail = ready_detail(&[PATH]).0;
    let request = detail.inspection_mut().begin(
        InspectionMode::History,
        PATH.to_owned(),
        REVISION.to_owned(),
    );
    detail.inspection_mut().mark_outside_window();
    assert_eq!(
        detail.inspection().status(),
        InspectionStatus::Unavailable(Unavailable::OutsideWindow)
    );
    assert_eq!(detail.inspection().mode(), Some(InspectionMode::History));
    assert_eq!(detail.status(), DetailStatus::Ready);
    let outcome = Ok(FileInspection::History(history(HISTORY_ENTRIES)));
    assert_eq!(detail.inspection_mut().apply(request.generation, outcome), InspectionEffect::Stale);
    assert!(!Unavailable::OutsideWindow.line().is_empty());
    assert!(!Unavailable::OutsideWindow.detail().is_empty());
}

#[test]
fn selecting_a_file_exposes_its_path_for_inspection() {
    let paths = ["a.rs", "b.rs"];
    let (mut detail, _) = ready_detail(&paths);
    assert!(detail.selected_path().is_none());
    assert!(detail.select(1).is_some());
    assert_eq!(detail.selected_path(), Some("b.rs"));
}
