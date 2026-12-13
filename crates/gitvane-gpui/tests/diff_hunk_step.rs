use std::sync::Arc;

use gitvane_gpui::model::{DiffLayout, DiffModel, DiffRow};
use shared_types::{DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin};

const HUNK_COUNT: usize = 3;
const LINES_PER_HUNK: u32 = 2;

fn hunk(index: u32) -> DiffHunk {
    let start = index * 10 + 1;
    DiffHunk {
        selection: None,
        header: format!("@@ -{start},{LINES_PER_HUNK} +{start},{LINES_PER_HUNK} @@"),
        old_start: start,
        old_lines: LINES_PER_HUNK,
        new_start: start,
        new_lines: LINES_PER_HUNK,
        lines: (start..start + LINES_PER_HUNK)
            .map(|number| DiffLine {
                origin: DiffLineOrigin::Context,
                old_lineno: Some(number),
                new_lineno: Some(number),
                content: format!("line {number}\n"),
                raw_content: Vec::new(),
            })
            .collect(),
    }
}

fn ready(layout: DiffLayout) -> DiffModel {
    let file = DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some("a.rs".to_owned()),
        new_path: Some("a.rs".to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: (0..HUNK_COUNT as u32).map(hunk).collect(),
    };
    let mut model = DiffModel::default();
    model.set_layout(layout);
    let generation = model.begin("abc1234");
    model.apply(generation, Ok(vec![Arc::new(file)]));
    model
}

fn hunk_rows(model: &DiffModel) -> Vec<usize> {
    model
        .visible(0..model.len())
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, DiffRow::Hunk { .. }))
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn stepping_walks_every_hunk_in_both_layouts_and_stops_at_the_ends() {
    for layout in [DiffLayout::Unified, DiffLayout::Split] {
        let model = ready(layout);
        let rows = hunk_rows(&model);
        assert_eq!(rows.len(), HUNK_COUNT);
        let mut top = 0;
        let mut visited = Vec::new();
        while let Some(next) = model.hunk_step(top, true) {
            visited.push(next);
            top = next;
        }
        assert_eq!(visited, rows);
        assert_eq!(model.hunk_step(top, true), None);
        let mut backward = Vec::new();
        while let Some(previous) = model.hunk_step(top, false) {
            backward.push(previous);
            top = previous;
        }
        assert_eq!(backward, rows.iter().rev().skip(1).copied().collect::<Vec<_>>());
        assert_eq!(model.hunk_step(rows[0], false), None);
    }
}

#[test]
fn position_counts_the_hunk_at_or_above_the_top_row() {
    let model = ready(DiffLayout::Unified);
    let rows = hunk_rows(&model);
    assert_eq!(rows.len(), HUNK_COUNT);
    assert_eq!(model.hunk_position(0), Some((1, HUNK_COUNT)));
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(model.hunk_position(*row), Some((index + 1, HUNK_COUNT)));
        assert_eq!(model.hunk_position(row + 1), Some((index + 1, HUNK_COUNT)));
    }
    assert_eq!(DiffModel::default().hunk_position(0), None);
}
