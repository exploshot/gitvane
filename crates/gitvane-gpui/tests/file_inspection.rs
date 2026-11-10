use std::path::PathBuf;

use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, FileInspection, InspectionEffect, InspectionMode,
    InspectionStatus, LineCounts, Unavailable,
};
use gitvane_gpui::theme;
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFileStats, DiffFileStatus, DiffFileSummary, FileBlame, FileBlameLine,
    FileHistoryEntry, RepositoryUnavailableReason, Signature,
};

const PATH: &str = "src/lib.rs";
const REVISION: &str = "abc123";
const HISTORY_ENTRIES: usize = 3;
const BLAME_LINES: usize = 4;
const TIMESTAMP: i64 = 1_700_000_000;

fn history(count: usize) -> Vec<FileHistoryEntry> {
    (0..count)
        .map(|index| FileHistoryEntry {
            sha: format!("{:x}{:039}", index + 1, 0),
            path: PATH.to_owned(),
            previous_path: None,
            parent_sha: None,
            summary: format!("change {index}"),
            timestamp: TIMESTAMP,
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
                timestamp: TIMESTAMP,
                summary: format!("change {index}"),
                parent_sha: (index % 2 == 0).then(|| format!("{:x}{:039}", index + 9, 0)),
                parent_path: (index % 2 == 0).then(|| PATH.to_owned()),
            })
            .collect(),
    }
}

fn ready_detail(paths: &[&str]) -> (DetailModel, u64) {
    let signature = Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: TIMESTAMP,
        offset_minutes: 0,
    };
    let node = CommitNode {
        sha: REVISION.to_owned(),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: "commit".to_owned(),
        body: None,
    };
    let mut detail = DetailModel::default();
    let generation = detail.begin(CommitHeader::new(&node, "date"));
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
        .apply(request.generation, Err(Error::Validation { reason: "broken".to_owned() }));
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
    assert_eq!(cases.len(), 6);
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
fn diff_stats_join_files_by_path_and_ignore_unavailable_entries() {
    let paths = ["a.rs", "b.rs", "c.rs"];
    let (mut detail, generation) = ready_detail(&paths);
    assert_eq!(detail.len(), paths.len());
    let stats = vec![
        ready_stat("a.rs", 7, 3),
        DiffFileStats::Unavailable { path: "b.rs".to_owned(), reason: "binary".to_owned() },
        DiffFileStats::Truncated { shown: 2, total: 3 },
    ];
    assert_eq!(detail.apply_stats(generation, Ok(stats)), DetailEffect::Applied);
    let counts: Vec<Option<LineCounts>> =
        detail.visible(0..paths.len()).iter().map(|file| file.counts).collect();
    assert_eq!(counts.len(), paths.len());
    assert_eq!(counts, [Some(LineCounts { additions: 7, deletions: 3 }), None, None]);
    assert_eq!(detail.apply_stats(generation + 1, Ok(Vec::new())), DetailEffect::Stale);
    assert!(matches!(
        detail.apply_stats(generation, Err(Error::Validation { reason: "broken".to_owned() })),
        DetailEffect::Failed(_)
    ));
}

#[test]
fn selecting_a_file_exposes_its_path_for_inspection() {
    let paths = ["a.rs", "b.rs"];
    let (mut detail, _) = ready_detail(&paths);
    assert!(detail.selected_path().is_none());
    assert!(detail.select(1).is_some());
    assert_eq!(detail.selected_path(), Some("b.rs"));
}
