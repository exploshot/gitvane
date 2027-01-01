use crate::diff_support::{file, numbered_line as line};
use gitvane_gpui::model::{
    DiffEffect, DiffLayout, DiffModel, DiffRow, DiffStatus, FileState, HunkAction, LineAnchor,
    SourceEditModel, SourceEffect, SourcePhase, WorkingMutation,
};
use shared_errors::Error;
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, DiffSide, HunkLineSelection,
    HunkSelection, WorkingFileRead, WorkingFileSave, WorkingFileUnavailable, WorkingFileVersion,
};
use workspace_runtime::mutations::MutationOperation;

const SHORT: &str = "abc1234";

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
fn a_stale_diff_never_overwrites_a_newer_one() {
    let mut model = DiffModel::default();
    let first = model.begin("first");
    let second = model.begin("second");
    assert_eq!(model.apply(first, Ok(vec![file("a.rs", Vec::new())])), DiffEffect::Stale);
    assert_eq!(model.status(), DiffStatus::Loading);
    assert_eq!(model.apply(first, Err::<Vec<DiffFile>, _>(failure())), DiffEffect::Stale);
    assert_eq!(model.apply(second, Ok(vec![file("a.rs", Vec::new())])), DiffEffect::Applied);
    assert_eq!(model.subject(), Some("second"));
}

#[test]
fn split_rows_pair_deletions_with_additions_and_leave_empty_sides() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file("a.rs", vec![mixed_hunk()])]));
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
fn a_line_of_the_old_side_is_found_among_the_deletions() {
    for layout in [DiffLayout::Unified, DiffLayout::Split] {
        let mut model = DiffModel::default();
        let generation = model.begin(SHORT);
        let shifted = DiffLine { new_lineno: Some(5), ..line(DiffLineOrigin::Context, 4) };
        let lines =
            vec![line(DiffLineOrigin::Addition, 4), shifted, line(DiffLineOrigin::Deletion, 5)];
        model.apply(generation, Ok(vec![file("a.rs", vec![hunk(lines)])]));
        model.set_layout(layout);
        let row = model.reveal_line("a.rs", DiffSide::Old, 5).unwrap();
        let found = match &model.visible(row..row + 1)[0] {
            DiffRow::Unified(view) => Some(view),
            DiffRow::Split { old, .. } => old.as_ref(),
            _ => None,
        };
        assert_eq!(found.and_then(|view| view.old_lineno), Some(5));
    }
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

#[test]
fn toggled_lines_become_a_line_selection_and_clear_on_reload() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file("a.rs", vec![selectable_hunk(), mixed_hunk()])]));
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
    model.apply(next, Ok(vec![file("a.rs", vec![selectable_hunk()])]));
    assert!(!model.is_chosen(anchor(0, 2)));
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
fn chosen_lines_reach_every_hunk_mutation_as_a_line_selection() {
    let mut model = DiffModel::default();
    let generation = model.begin(SHORT);
    model.apply(generation, Ok(vec![file("a.rs", vec![selectable_hunk()])]));
    model.toggle_line(anchor(0, 1));
    let selection = model.hunk_selection(0, 0).expect("selectable hunk");
    assert_eq!(selection.lines, HunkLineSelection::Lines { line_indices: vec![1] });
    for action in [HunkAction::Stage, HunkAction::Unstage, HunkAction::Discard] {
        let plan = WorkingMutation::for_hunk(action, selection.clone());
        let carried = match plan.operations.as_slice() {
            [MutationOperation::StageHunk { selection }]
            | [MutationOperation::UnstageHunk { selection }]
            | [MutationOperation::DiscardHunk { selection, .. }] => selection.clone(),
            other => panic!("unexpected plan {other:?}"),
        };
        assert_eq!(carried, selection);
    }
}

#[test]
fn file_view_retains_each_unavailable_reason() {
    let mut state = FileState::default();
    let refused =
        Error::FileInspectionRefused { path: "huge.txt".into(), reason: "file exceeds limit" };
    let expected = refused.to_string();
    assert!(state.settle(Err(refused)).is_none());
    assert!(matches!(&state, FileState::Unavailable(Some(reason)) if *reason == expected));
    state = FileState::read("binary.dat", vec![255]);
    assert!(matches!(&state, FileState::Unavailable(Some(reason)) if !reason.is_empty()));
    assert!(
        matches!(FileState::read("a.txt", b"hello".to_vec()), FileState::Ready(text) if text == "hello")
    );
    assert!(state.settle(Err(Error::Validation { reason: "read failed".into() })).is_some());
    assert!(matches!(state, FileState::Unavailable(None)));
}

#[test]
fn oversized_added_asset_has_notice_rows_and_rejects_an_older_preview() {
    use gitvane_gpui::model::UassetPreview;
    use shared_types::{DiffBlob, UassetSummaryRead, WorkingBlob};

    let path = "added.uasset";
    let size = engine_git::MAX_UASSET_BLOB_BYTES as u64 + 1;
    let changed = DiffFile {
        old_path: None,
        new_path: Some(path.into()),
        status: DiffFileStatus::Added,
        binary: true,
        new_blob: Some(DiffBlob {
            working: Some(WorkingBlob { path: path.into(), modified: (1, 0) }),
            oid: None,
            bytes: size,
            lfs: None,
        }),
        ..file("a.rs", Vec::new())
    };
    let mut model = DiffModel::default();
    let first = model.begin("working");
    assert_eq!(model.apply(first, Ok(vec![changed.clone()])), DiffEffect::Applied);
    assert_eq!(model.pending_uassets().len(), 1);
    let rows = model.visible(0..model.len());
    assert_eq!(
        rows.iter()
            .filter(
                |row| matches!(row, DiffRow::MediaSlice { after: Some(key), .. } if key == path)
            )
            .count(),
        gitvane_gpui::theme::DIFF_UASSET_BLOCK_ROWS
    );
    assert_eq!(model.refresh(first, Ok(vec![changed.clone()])), DiffEffect::Unchanged);
    let mut rewritten = changed;
    let blob = rewritten.new_blob.as_mut().expect("asset blob");
    blob.working.as_mut().expect("working asset").modified = (2, 0);
    assert_eq!(model.refresh(first, Ok(vec![rewritten])), DiffEffect::Applied);
    let second = model.generation();
    assert_ne!(first, second);
    assert_eq!(
        model.apply_uasset(
            second,
            path,
            Ok((UassetPreview::Notice(UassetSummaryRead::TooLarge { size }), None))
        ),
        DiffEffect::Applied
    );
    assert_eq!(
        model.apply_uasset(
            first,
            path,
            Ok((UassetPreview::Notice(UassetSummaryRead::Malformed), None))
        ),
        DiffEffect::Stale
    );
    assert!(
        matches!(model.uasset_preview(Some(path)), Some(UassetPreview::Notice(UassetSummaryRead::TooLarge { size: actual })) if *actual == size)
    );
}
