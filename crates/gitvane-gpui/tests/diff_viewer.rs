use gitvane_gpui::atoms::visible_rows;
use gitvane_gpui::model::{
    DiffEffect, DiffLayout, DiffModel, DiffRow, DiffRowView, DiffStatus, ImageNotice, ImagePreview,
    SplitSide, flatten, image_preview,
};
use gitvane_gpui::theme;
use shared_errors::Error;
use shared_types::{
    DiffBlob, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, DiffTarget,
    ImageBlobRead,
};
use workspace_runtime::commit_diff::commit_diff_target;

const HUGE_DIFF_LINES: usize = 200_000;
const VIEWPORT_PX: f32 = 900.0;
const SHORT: &str = "abc1234";

fn line(origin: DiffLineOrigin, number: u32) -> DiffLine {
    DiffLine {
        origin,
        old_lineno: Some(number),
        new_lineno: Some(number),
        content: format!("line {number}\n"),
        raw_content: Vec::new(),
    }
}

fn hunk(lines: Vec<DiffLine>) -> DiffHunk {
    DiffHunk {
        selection: None,
        header: "@@ -1,4 +1,4 @@".to_owned(),
        old_start: 1,
        old_lines: 4,
        new_start: 1,
        new_lines: 4,
        lines,
    }
}

fn file(hunks: Vec<DiffHunk>) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some("a.rs".to_owned()),
        new_path: Some("a.rs".to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        hunks,
    }
}

fn image_file() -> DiffFile {
    DiffFile {
        binary: true,
        old_blob: Some(DiffBlob { oid: Some("old".to_owned()), bytes: 4 }),
        new_blob: Some(DiffBlob { oid: Some("new".to_owned()), bytes: 4 }),
        ..file(Vec::new())
    }
}

fn mixed_hunk() -> DiffHunk {
    hunk(vec![
        line(DiffLineOrigin::Context, 1),
        line(DiffLineOrigin::Deletion, 2),
        line(DiffLineOrigin::Deletion, 3),
        line(DiffLineOrigin::Addition, 2),
        line(DiffLineOrigin::Context, 4),
    ])
}

fn failure() -> Error {
    Error::Validation { reason: "broken".to_owned() }
}

#[test]
fn unified_and_split_rows_map_the_same_hunk_differently() {
    let files = vec![file(vec![mixed_hunk()])];
    let unified = flatten(&files, DiffLayout::Unified);
    let split = flatten(&files, DiffLayout::Split);
    assert_eq!(unified.len(), 7, "file + hunk + 5 lines");
    assert_eq!(split.len(), 6, "file + hunk + context + 2 pairs + context");
    assert_eq!(unified[2], DiffRow::Unified { file: 0, hunk: 0, line: 0 });
    assert_eq!(split[3], DiffRow::Split { file: 0, hunk: 0, old: Some(1), new: Some(3) });
    assert_eq!(split[4], DiffRow::Split { file: 0, hunk: 0, old: Some(2), new: None });
}

#[test]
fn toggling_the_layout_rebuilds_rows_without_a_reload() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    assert_eq!(model.len(), 7);
    model.set_layout(DiffLayout::Split);
    assert_eq!(model.len(), 6);
    assert_eq!(model.layout().other(), DiffLayout::Unified);
}

#[test]
fn a_huge_diff_mounts_a_bounded_window() {
    let bound = (VIEWPORT_PX / theme::COMMIT_ROW_HEIGHT_PX).ceil() as usize
        + 2 * theme::COMMIT_OVERSCAN_ROWS
        + 1;
    let lines = (0..HUGE_DIFF_LINES as u32).map(|n| line(DiffLineOrigin::Addition, n)).collect();
    let rows = flatten(&[file(vec![hunk(lines)])], DiffLayout::Unified);
    assert_eq!(rows.len(), HUGE_DIFF_LINES + 2);
    let mut checked = 0;
    let mut offset = 0.0;
    while offset < rows.len() as f32 * theme::COMMIT_ROW_HEIGHT_PX {
        let window = visible_rows(offset, VIEWPORT_PX, rows.len());
        assert!(window.len() <= bound, "window {window:?} exceeds {bound}");
        assert!(window.end <= rows.len());
        checked += 1;
        offset += VIEWPORT_PX;
    }
    assert!(checked >= HUGE_DIFF_LINES / 100, "only {checked} windows checked");
}

#[test]
fn a_stale_diff_never_overwrites_a_newer_one() {
    let mut model = DiffModel::default();
    let first = model.begin("first");
    let second = model.begin("second");
    assert_eq!(model.apply(first, Ok(vec![file(Vec::new())])), DiffEffect::Stale);
    assert_eq!(model.status(), DiffStatus::Loading);
    assert_eq!(model.apply(first, Err(failure())), DiffEffect::Stale);
    assert_eq!(model.apply(second, Ok(vec![file(Vec::new())])), DiffEffect::Applied);
    assert_eq!(model.subject(), Some("second"));
    assert_eq!(model.file_count(), 1);
}

#[test]
fn a_stale_image_never_lands_on_a_newer_diff() {
    let mut model = DiffModel::default();
    let first = model.begin("first");
    model.apply(first, Ok(vec![image_file()]));
    let second = model.begin("second");
    let outcome = model.apply_image(first, "old", Ok(ImageBlobRead::Unavailable));
    assert_eq!(outcome, DiffEffect::Stale);
    assert!(model.pending_images().is_empty());
    assert_eq!(second, model.generation());
}

#[test]
fn load_errors_map_to_failed_effects_with_the_detail() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    let effect = model.apply(generation, Err(failure()));
    assert_eq!(effect, DiffEffect::Failed(failure().to_string()));
    assert_eq!(model.status(), DiffStatus::Idle);
    assert!(model.is_empty());
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![image_file()]));
    let effect = model.apply_image(generation, "old", Err(failure()));
    assert_eq!(effect, DiffEffect::Failed(failure().to_string()));
}

#[test]
fn image_files_reserve_a_block_of_slice_rows_and_request_both_blobs() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![image_file()]));
    assert_eq!(model.len(), 1 + theme::DIFF_IMAGE_BLOCK_ROWS);
    let mut pending = model.pending_images();
    pending.sort();
    assert_eq!(pending, vec!["new".to_owned(), "old".to_owned()]);
    let mapped = [
        image_preview(ImageBlobRead::TooLarge { size: 1 }),
        image_preview(ImageBlobRead::Unsupported { size: 1 }),
        image_preview(ImageBlobRead::Unavailable),
    ];
    let notices: Vec<_> = mapped
        .iter()
        .map(|preview| match preview {
            ImagePreview::Notice(notice) => Some(*notice),
            ImagePreview::Ready(_) => None,
        })
        .collect();
    assert_eq!(
        notices,
        vec![
            Some(ImageNotice::TooLarge),
            Some(ImageNotice::Unsupported),
            Some(ImageNotice::Unavailable)
        ]
    );
}

#[test]
fn a_root_commit_diffs_against_the_empty_tree() {
    let root = commit_diff_target("c1", &[]);
    assert!(matches!(root, DiffTarget::EmptyTreeToTree { new_sha } if new_sha == "c1"));
    let child = commit_diff_target("c2", &["c1".to_owned(), "c0".to_owned()]);
    assert!(matches!(
        child,
        DiffTarget::TreeToTree { old_sha, new_sha } if old_sha == "c1" && new_sha == "c2"
    ));
}

#[test]
fn the_visible_window_is_clamped_and_typed() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    let total = model.len();
    let views = model.visible(0..total + 50);
    assert_eq!(views.len(), total);
    assert!(matches!(views[0], DiffRowView::File(_)));
    assert!(matches!(views[1], DiffRowView::Hunk { file: 0, hunk: 0, .. }));
    assert!(matches!(views[2], DiffRowView::Unified(_)));
    assert_eq!(model.visible(2..4).len(), 2);
    assert!(model.visible(total + 3..total + 9).is_empty());
    assert!(model.visible(4..2).is_empty());
}

#[test]
fn split_rows_distinguish_empty_sides_from_missing_lines() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    model.set_layout(DiffLayout::Split);
    let views = model.visible(0..model.len());
    let sides: Vec<_> = views
        .iter()
        .filter_map(|view| match view {
            DiffRowView::Split { old, new } => Some((*old, *new)),
            _ => None,
        })
        .collect();
    assert_eq!(sides.len(), 4);
    assert!(matches!(sides[2], (SplitSide::Line(_), SplitSide::Empty)));
    assert!(sides.iter().all(|(old, new)| {
        !matches!(old, SplitSide::Missing) && !matches!(new, SplitSide::Missing)
    }));
}

#[test]
fn image_slices_carry_their_preview_state_until_the_blobs_land() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![image_file()]));
    let views = model.visible(0..model.len());
    let slices = views
        .iter()
        .filter(|view| {
            matches!(
                view,
                DiffRowView::ImageSlice {
                    before: Some(ImagePreview::Notice(ImageNotice::Loading)),
                    after: Some(ImagePreview::Notice(ImageNotice::Loading)),
                    ..
                }
            )
        })
        .count();
    assert_eq!(slices, theme::DIFF_IMAGE_BLOCK_ROWS);
    assert!(!views.iter().any(|view| matches!(view, DiffRowView::Missing)));
}
