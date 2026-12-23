use gitvane_gpui::copy::WORKING_DIFF_SUBJECT;
use gitvane_gpui::model::{DiffEffect, DiffModel, DiffStatus};
use shared_types::{DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin};

const COMPARE_SUBJECT: &str = "abc1234..def5678";
const LINE_COUNT: u32 = 3;
const VIEWPORT_PX: f32 = 900.0;

fn file(lines: u32) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some("a.rs".to_owned()),
        new_path: Some("a.rs".to_owned()),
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
        content_unchanged: false,
    }
}

#[test]
fn reloading_the_working_diff_in_place_keeps_the_loaded_view() {
    let mut model = DiffModel::default();
    let generation = model.begin(WORKING_DIFF_SUBJECT);
    model.apply(generation, Ok(vec![file(LINE_COUNT)]));
    let total = model.row_heights(VIEWPORT_PX).total_px();
    assert!(model.reloads_in_place());

    let unchanged = model.refresh(generation, Ok(vec![file(LINE_COUNT)]));
    assert_eq!(unchanged, DiffEffect::Unchanged);
    assert_eq!(model.status(), DiffStatus::Ready);
    assert_eq!(model.generation(), generation);
    assert_eq!(model.row_heights(VIEWPORT_PX).total_px(), total);

    let changed = model.refresh(generation, Ok(vec![file(LINE_COUNT + 1)]));
    assert_eq!(changed, DiffEffect::Applied);
    assert_eq!(model.status(), DiffStatus::Ready);
    assert_eq!(model.subject(), Some(WORKING_DIFF_SUBJECT));
    assert_eq!(model.refresh(generation, Ok(Vec::new())), DiffEffect::Stale);

    model.begin(COMPARE_SUBJECT);
    assert!(!model.reloads_in_place());
}
