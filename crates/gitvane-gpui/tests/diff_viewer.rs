use std::sync::Arc;

use gitvane_gpui::atoms::visible_rows;
use gitvane_gpui::model::{
    Anchoring, ContextIntent, DiffEffect, DiffLayout, DiffLineView, DiffModel, DiffRow, DiffStatus,
    HunkAction, ImageNotice, ImagePreview, LineAnchor, SourceEditModel, SourceEffect, SourcePhase,
    SplitDrag, SplitSide, TokenCache, WorkingMutation, flatten, image_preview,
};
use gitvane_gpui::{copy, theme};
use shared_errors::Error;
use shared_types::{
    DiffBlob, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, DiffTarget,
    HunkLineSelection, HunkSelection, ImageBlobRead, WorkingFileRead, WorkingFileSave,
    WorkingFileUnavailable, WorkingFileVersion,
};
use workspace_runtime::commit_diff::commit_diff_target;
use workspace_runtime::mutations::MutationOperation;

const HUGE_DIFF_LINES: usize = 200_000;
const VIEWPORT_PX: f32 = 900.0;
const BYTES_PER_MIB: usize = 1024 * 1024;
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
        encoding: None,
        hunks,
    }
}

fn blobs() -> (Option<DiffBlob>, Option<DiffBlob>) {
    (
        Some(DiffBlob { oid: Some("old".to_owned()), bytes: 4 }),
        Some(DiffBlob { oid: Some("new".to_owned()), bytes: 4 }),
    )
}

fn with_blobs(path: &str, binary: bool, hunks: Vec<DiffHunk>) -> DiffFile {
    let (old_blob, new_blob) = blobs();
    DiffFile {
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        binary,
        old_blob,
        new_blob,
        ..file(hunks)
    }
}

fn image_file() -> DiffFile {
    with_blobs("logo.png", true, Vec::new())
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

fn flattened(files: &[Arc<DiffFile>], layout: DiffLayout) -> Vec<DiffRow> {
    let mut tokens = TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY);
    flatten(files, &[], layout, Anchoring::Staging, &mut tokens)
}

fn failure() -> Error {
    Error::Validation { reason: "broken".to_owned() }
}

#[test]
fn unified_and_split_rows_map_the_same_hunk_differently() {
    let files = vec![Arc::new(file(vec![mixed_hunk()]))];
    let unified = flattened(&files, DiffLayout::Unified);
    let split = flattened(&files, DiffLayout::Split);
    assert_eq!(unified.len(), 7, "file + hunk + 5 lines");
    assert_eq!(split.len(), 6, "file + hunk + context + 2 pairs + context");
    assert!(matches!(&unified[2], DiffRow::Unified(view) if view.text == "line 1"));
    let pair = |row: &DiffRow| match row {
        DiffRow::Split { old, new } => Some((
            old.as_ref().map(|view| view.text.to_string()),
            new.as_ref().map(|view| view.text.to_string()),
        )),
        _ => None,
    };
    assert_eq!(pair(&split[3]), Some((Some("line 2".to_owned()), Some("line 2".to_owned()))));
    assert_eq!(pair(&split[4]), Some((Some("line 3".to_owned()), None)));
}

#[test]
fn toggling_the_layout_rebuilds_rows_without_a_reload() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    assert_eq!(model.len(), 7);
    model.set_layout(DiffLayout::Split);
    assert_eq!(model.len(), 6);
    assert_eq!(model.layout(), DiffLayout::Split);
}

#[test]
fn folded_hunks_hide_their_lines_until_reopened_or_reloaded() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk(), mixed_hunk()])]));
    let open = model.len();
    model.fold(0, 0, ContextIntent::Fold);
    assert_eq!(model.len(), open - 5);
    assert!(!model.all_folded());
    model.fold(0, 0, ContextIntent::FoldAll);
    assert!(model.all_folded());
    assert_eq!(model.len(), 3, "file + two hunk headers");
    model.fold(0, 0, ContextIntent::FoldAll);
    assert_eq!(model.len(), open);
    model.fold(0, 0, ContextIntent::FoldAll);
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk(), mixed_hunk()])]));
    assert_eq!(model.len(), open);
}

#[test]
fn a_jump_into_a_folded_hunk_of_the_open_file_unfolds_it() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    let open = model.len();
    model.fold(0, 0, ContextIntent::FoldAll);
    let row = model.reveal_new_line("a.rs", 4);
    assert_eq!((model.len(), row), (open, Some(open - 1)));
}

#[test]
fn a_huge_diff_mounts_a_bounded_window() {
    let bound =
        (VIEWPORT_PX / theme::ROW_H_DENSE_PX).ceil() as usize + 2 * theme::COMMIT_OVERSCAN_ROWS + 1;
    let lines = (0..HUGE_DIFF_LINES as u32).map(|n| line(DiffLineOrigin::Addition, n)).collect();
    let rows = flattened(&[Arc::new(file(vec![hunk(lines)]))], DiffLayout::Unified);
    assert_eq!(rows.len(), HUGE_DIFF_LINES + 2);
    let mut checked = 0;
    let mut offset = 0.0;
    while offset < rows.len() as f32 * theme::ROW_H_DENSE_PX {
        let window = visible_rows(theme::ROW_H_DENSE_PX, offset, VIEWPORT_PX, rows.len());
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
    assert_eq!(model.apply(first, Err::<Vec<DiffFile>, _>(failure())), DiffEffect::Stale);
    assert_eq!(model.apply(second, Ok(vec![file(Vec::new())])), DiffEffect::Applied);
    assert_eq!(model.subject(), Some("second"));
}

#[test]
fn resetting_clears_the_diff_and_discards_the_pending_load() {
    let mut model = DiffModel::default();
    let loaded = model.begin("loaded");
    model.apply(loaded, Ok(vec![file(vec![mixed_hunk()])]));
    let pending = model.begin("pending");
    model.reset();
    assert_eq!(model.status(), DiffStatus::Idle);
    assert_eq!(model.subject(), None);
    assert!(model.is_empty());
    assert_eq!(model.apply(pending, Ok(vec![file(Vec::new())])), DiffEffect::Stale);
}

#[test]
fn a_stale_image_never_lands_on_a_newer_diff() {
    let mut model = DiffModel::default();
    let first = model.begin("first");
    model.apply(first, Ok(vec![image_file()]));
    let second = model.begin("second");
    let outcome =
        model.apply_image(first, "old", Ok(ImageBlobRead::Unavailable), |_| Err(failure()));
    assert_eq!(outcome, DiffEffect::Stale);
    assert!(model.pending_images().is_empty());
    assert_eq!(second, model.generation());
}

#[test]
fn load_errors_map_to_failed_effects_with_the_detail() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    let effect = model.apply(generation, Err::<Vec<DiffFile>, _>(failure()));
    assert_eq!(effect, DiffEffect::Failed(failure().to_string()));
    assert_eq!(model.status(), DiffStatus::Failed);
    assert!(model.is_empty());
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![image_file()]));
    let effect = model.apply_image(generation, "old", Err(failure()), |_| Err(failure()));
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
        image_preview(ImageBlobRead::TooLarge { size: 1 }, |_| Err(failure())).0,
        image_preview(ImageBlobRead::Unsupported { size: 1 }, |_| Err(failure())).0,
        image_preview(ImageBlobRead::Unavailable, |_| Err(failure())).0,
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
            Some(ImageNotice::TooLarge { bytes: 1 }),
            Some(ImageNotice::Unsupported { bytes: 1 }),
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
fn the_visible_window_is_clamped() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    let total = model.len();
    assert_eq!(model.visible(0..total + 50).len(), total);
    assert!(matches!(model.visible(0..total)[0], DiffRow::File(_)));
    assert!(matches!(model.visible(0..total)[1], DiffRow::Hunk { file: 0, hunk: 0, .. }));
    assert!(matches!(model.visible(0..total)[2], DiffRow::Unified(_)));
    assert_eq!(model.visible(2..4).len(), 2);
    assert!(model.visible(total + 3..total + 9).is_empty());
    assert!(model.visible(total..total - 1).is_empty());
}

#[test]
fn split_rows_pair_deletions_with_additions_and_leave_empty_sides() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![mixed_hunk()])]));
    model.set_layout(DiffLayout::Split);
    let sides: Vec<_> = model
        .visible(0..model.len())
        .iter()
        .filter_map(|row| match row {
            DiffRow::Split { old, new } => Some((old.is_some(), new.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(sides, vec![(true, true), (true, true), (true, false), (true, true)]);
}

#[test]
fn text_files_with_blobs_request_no_images() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![with_blobs("a.rs", false, vec![mixed_hunk()])]));
    assert!(model.pending_images().is_empty());
    assert_eq!(model.len(), 7);
}

#[test]
fn non_image_binaries_render_the_binary_row_and_request_no_images() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![with_blobs("bundle.zip", true, Vec::new())]));
    assert!(model.pending_images().is_empty());
    assert_eq!(model.len(), 2);
    assert!(matches!(model.visible(0..2)[1], DiffRow::Binary));
}

#[test]
fn image_slices_carry_their_blob_ids_until_the_previews_land() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![image_file()]));
    let slices = model
        .visible(0..model.len())
        .iter()
        .filter(|row| {
            matches!(row, DiffRow::ImageSlice { before: Some(before), after: Some(after), .. }
                if before == "old" && after == "new")
        })
        .count();
    assert_eq!(slices, theme::DIFF_IMAGE_BLOCK_ROWS);
    assert!(matches!(model.preview(Some("old")), Some(ImagePreview::Notice(ImageNotice::Loading))));
}

fn selectable_hunk() -> DiffHunk {
    DiffHunk {
        selection: Some(HunkSelection {
            id: "hunk-a".to_owned(),
            lines: HunkLineSelection::WholeHunk,
        }),
        ..mixed_hunk()
    }
}

fn anchor(hunk: usize, index: u32) -> LineAnchor {
    LineAnchor { file: 0, hunk, index }
}

fn anchors_of(rows: &[DiffRow]) -> Vec<LineAnchor> {
    let of = |view: &DiffLineView| view.anchor;
    rows.iter()
        .flat_map(|row| match row {
            DiffRow::Unified(view) => vec![of(view)],
            DiffRow::Split { old, new } => {
                vec![old.as_ref().and_then(of), new.as_ref().and_then(of)]
            }
            _ => Vec::new(),
        })
        .flatten()
        .collect()
}

#[test]
fn only_changed_lines_of_selectable_hunks_carry_an_anchor() {
    let files = vec![Arc::new(file(vec![selectable_hunk(), mixed_hunk()]))];
    let unified = anchors_of(&flattened(&files, DiffLayout::Unified));
    assert_eq!(unified.len(), 3, "three changed lines in the one selectable hunk");
    assert!(unified.iter().all(|anchor| anchor.hunk == 0));
    let split = anchors_of(&flattened(&files, DiffLayout::Split));
    assert_eq!(split.len(), unified.len());
}

#[test]
fn toggled_lines_become_a_line_selection_and_clear_on_reload() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![selectable_hunk(), mixed_hunk()])]));
    assert!(matches!(
        model.hunk_selection(0, 0).map(|selection| selection.lines),
        Some(HunkLineSelection::WholeHunk)
    ));
    model.toggle_line(anchor(0, 3));
    model.toggle_line(anchor(0, 1));
    model.toggle_line(anchor(0, 0));
    model.toggle_line(anchor(1, 1));
    assert_eq!(model.chosen_count(0, 0), 2, "context and unselectable hunks are refused");
    assert_eq!(model.chosen_count(0, 1), 0);
    assert!(model.is_chosen(anchor(0, 1)) && !model.is_chosen(anchor(0, 2)));
    let selection = model.hunk_selection(0, 0).map(|selection| selection.lines);
    assert_eq!(selection, Some(HunkLineSelection::Lines { line_indices: vec![1, 3] }));
    model.toggle_line(anchor(0, 1));
    model.toggle_line(anchor(0, 3));
    assert!(matches!(
        model.hunk_selection(0, 0).map(|selection| selection.lines),
        Some(HunkLineSelection::WholeHunk)
    ));
    model.toggle_line(anchor(0, 2));
    let next = model.begin(SHORT);
    assert_eq!(model.chosen_count(0, 0), 0);
    model.apply(next, Ok(vec![file(vec![selectable_hunk()])]));
    assert!(!model.is_chosen(anchor(0, 2)));
}

const DRAG_ORIGIN_Y: f32 = 500.0;
const DRAG_DELTA: f32 = 50.0;
const DRAG_OVERSHOOT: f32 = 10_000.0;

#[test]
fn dragging_the_diff_handle_up_grows_the_pane_within_its_bounds() {
    let start = theme::DIFF_DEFAULT_HEIGHT_PX;
    let drag = SplitDrag::begin(SplitSide::Diff, DRAG_ORIGIN_Y, start);
    assert_eq!(drag.side(), SplitSide::Diff);
    assert_eq!(drag.size_at(DRAG_ORIGIN_Y - DRAG_DELTA), start + DRAG_DELTA);
    assert_eq!(drag.size_at(DRAG_ORIGIN_Y - DRAG_OVERSHOOT), theme::DIFF_MAX_HEIGHT_PX);
    assert_eq!(drag.size_at(DRAG_ORIGIN_Y + DRAG_OVERSHOOT), theme::DIFF_MIN_HEIGHT_PX);
}

const EDIT_PATH: &str = "src/main.rs";
const EDIT_ORIGINAL: &str = "fn main() {}\n";
const EDIT_CHANGED: &str = "fn main() { run(); }\n";

fn version() -> WorkingFileVersion {
    WorkingFileVersion {
        scope: "worktree".to_owned(),
        identity: "id".to_owned(),
        blob_oid: "abc".to_owned(),
        mode: 0o100644,
    }
}

fn editable() -> Result<WorkingFileRead, Error> {
    Ok(WorkingFileRead::Editable {
        path: EDIT_PATH.to_owned(),
        content: EDIT_ORIGINAL.to_owned(),
        version: version(),
    })
}

fn opened() -> (SourceEditModel, u64) {
    let mut model = SourceEditModel::default();
    let generation = model.begin_open(EDIT_PATH);
    assert_eq!(model.phase(), SourcePhase::Loading);
    assert_eq!(model.apply_read(generation, editable()), SourceEffect::Opened);
    (model, generation)
}

#[test]
fn editing_the_source_tracks_dirt_and_saves_with_the_read_version() {
    let (mut model, _) = opened();
    assert!(!model.dirty());
    assert!(model.begin_save().is_none());
    model.edit(EDIT_CHANGED.to_owned());
    assert!(model.dirty());
    let (generation, request) = model.begin_save().expect("dirty edit saves");
    assert_eq!(request.path, EDIT_PATH);
    assert_eq!(request.content, EDIT_CHANGED);
    assert_eq!(request.version, version());
    assert_eq!(model.phase(), SourcePhase::Saving);
    let saved = Ok(WorkingFileSave { path: EDIT_PATH.to_owned(), version: version() });
    assert_eq!(model.apply_save(generation, saved), SourceEffect::Saved);
    assert_eq!(model.phase(), SourcePhase::Closed);
}

#[test]
fn a_stale_or_published_save_keeps_the_text_and_offers_reload() {
    let refusals = [
        Error::WorkingFileStale { path: EDIT_PATH.to_owned() },
        Error::WorkingFilePublished { path: EDIT_PATH.to_owned(), detail: String::new() },
    ];
    for refusal in refusals {
        let (mut model, _) = opened();
        model.edit(EDIT_CHANGED.to_owned());
        let (generation, _) = model.begin_save().expect("dirty edit saves");
        assert!(matches!(model.apply_save(generation, Err(refusal)), SourceEffect::Failed(_)));
        assert_eq!(model.phase(), SourcePhase::Editing);
        assert!(model.stale());
        assert_eq!(model.content(), EDIT_CHANGED);
    }
    let (mut model, _) = opened();
    model.edit(EDIT_CHANGED.to_owned());
    let (generation, _) = model.begin_save().expect("dirty edit saves");
    let failure = Error::WorkingFileStale { path: EDIT_PATH.to_owned() };
    model.apply_save(generation, Err(failure));
    let reload = model.begin_open(EDIT_PATH);
    assert_eq!(model.apply_read(reload, editable()), SourceEffect::Opened);
    assert!(!model.stale());
    assert!(!model.dirty());
}

#[test]
fn unavailable_files_and_superseded_reads_never_open_the_editor() {
    let mut model = SourceEditModel::default();
    let first = model.begin_open(EDIT_PATH);
    let second = model.begin_open(EDIT_PATH);
    assert_eq!(model.apply_read(first, editable()), SourceEffect::Stale);
    let binary = Ok(WorkingFileRead::Unavailable {
        path: EDIT_PATH.to_owned(),
        reason: WorkingFileUnavailable::Binary,
    });
    assert!(matches!(model.apply_read(second, binary), SourceEffect::Refused(_)));
    assert_eq!(model.phase(), SourcePhase::Closed);
    let third = model.begin_open(EDIT_PATH);
    model.close();
    assert_eq!(model.apply_read(third, editable()), SourceEffect::Stale);
    assert_eq!(model.phase(), SourcePhase::Closed);
}

#[test]
fn a_dirty_edit_refuses_to_close_and_keeps_its_text() {
    let (mut model, _) = opened();
    model.edit(EDIT_CHANGED.to_owned());
    assert!(!model.close_unless_dirty());
    assert_eq!(model.phase(), SourcePhase::Editing);
    assert_eq!(model.content(), EDIT_CHANGED);
    assert!(model.begin_save().is_some());
}

#[test]
fn a_clean_edit_closes_when_the_selection_or_a_refresh_moves_on() {
    let (mut model, _) = opened();
    assert!(model.close_unless_dirty());
    assert_eq!(model.phase(), SourcePhase::Closed);
    assert!(model.close_unless_dirty());
}

#[test]
fn a_too_large_file_refusal_quotes_the_engine_limit() {
    let mut model = SourceEditModel::default();
    let generation = model.begin_open(EDIT_PATH);
    let read = Ok(WorkingFileRead::Unavailable {
        path: EDIT_PATH.to_owned(),
        reason: WorkingFileUnavailable::TooLarge,
    });
    assert_eq!(model.apply_read(generation, read), SourceEffect::Refused(copy::source_too_large()));
    let mebibytes = git_engine::MAX_EDIT_BYTES / BYTES_PER_MIB;
    assert!(copy::source_too_large().contains(&mebibytes.to_string()));
}

#[test]
fn chosen_lines_reach_every_hunk_mutation_as_a_line_selection() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file(vec![selectable_hunk()])]));
    model.toggle_line(anchor(0, 1));
    let selection = model.hunk_selection(0, 0).expect("selectable hunk");
    assert_eq!(selection.lines, HunkLineSelection::Lines { line_indices: vec![1] });
    for action in [HunkAction::Stage, HunkAction::Unstage, HunkAction::Discard] {
        let plan = WorkingMutation::for_hunk(action, selection.clone());
        let carried = match plan.operations.as_slice() {
            [MutationOperation::StageHunk { selection }]
            | [MutationOperation::UnstageHunk { selection }]
            | [MutationOperation::DiscardHunk { selection }] => selection.clone(),
            other => panic!("unexpected plan {other:?}"),
        };
        assert_eq!(carried, selection);
    }
}

#[test]
fn file_view_retains_each_unavailable_reason() {
    use gitvane_gpui::organisms::FileContent;
    let refused =
        Error::FileInspectionRefused { path: "huge.txt".into(), reason: "file exceeds limit" };
    let expected = refused.to_string();
    let FileContent::Unavailable(reason) =
        FileContent::from_read(Err(refused)).expect("unavailable pane")
    else {
        panic!("refused file became text");
    };
    let _: &gpui::SharedString = &reason;
    assert_eq!(reason, expected);
    let FileContent::Unavailable(reason) =
        FileContent::from_read(Ok(vec![255])).expect("unavailable pane")
    else {
        panic!("invalid UTF-8 became text");
    };
    assert!(!reason.is_empty());
    assert!(
        matches!(FileContent::from_read(Ok(b"hello".to_vec())).unwrap(), FileContent::Text(text) if text == "hello")
    );
    assert!(
        FileContent::from_read(Err(Error::Validation { reason: "read failed".into() })).is_err()
    );
}
