use gitvane_gpui::model::{DiffEffect, DiffModel, DiffStatus};
use shared_types::{DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin};

const SUBJECT: &str = "working";
const LINE_COUNT: u32 = 3;
const VIEWPORT_PX: f32 = 900.0;

fn file(path: &str, lines: u32) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: vec![DiffHunk {
            selection: None,
            header: "@@ -1 +1 @@".to_owned(),
            old_start: 1,
            old_lines: lines,
            new_start: 1,
            new_lines: lines,
            lines: (1..=lines)
                .map(|number| DiffLine {
                    origin: DiffLineOrigin::Addition,
                    old_lineno: None,
                    new_lineno: Some(number),
                    content: format!("line {number}\n"),
                    raw_content: Vec::new(),
                })
                .collect(),
        }],
    }
}

fn loaded(files: Vec<DiffFile>) -> DiffModel {
    let mut model = DiffModel::default();
    let generation = model.begin(SUBJECT);
    model.apply(generation, Ok(files));
    model
}

#[test]
fn an_equal_reload_leaves_the_loaded_diff_untouched() {
    let mut model = loaded(vec![file("a.rs", LINE_COUNT)]);
    let rows = model.row_heights(VIEWPORT_PX).total_px();
    let generation = model.generation();
    let effect = model.refresh(generation, Ok(vec![file("a.rs", LINE_COUNT)]));
    assert_eq!(effect, DiffEffect::Unchanged);
    assert_eq!(model.status(), DiffStatus::Ready);
    assert_eq!(model.subject(), Some(SUBJECT));
    assert_eq!(model.generation(), generation);
    assert_eq!(model.row_heights(VIEWPORT_PX).total_px(), rows);
}

#[test]
fn a_changed_reload_swaps_content_without_clearing_it_first() {
    let mut model = loaded(vec![file("a.rs", LINE_COUNT)]);
    let generation = model.generation();
    let effect = model.refresh(generation, Ok(vec![file("a.rs", LINE_COUNT + 1)]));
    assert_eq!(effect, DiffEffect::Applied);
    assert_eq!(model.status(), DiffStatus::Ready);
    assert_eq!(model.subject(), Some(SUBJECT));
    assert_ne!(model.generation(), generation);
    assert_eq!(model.refresh(generation, Ok(Vec::new())), DiffEffect::Stale);
}
