use std::path::Path;

use gitvane_gpui::copy::JOB_CONTEXT_DELETE;
use gitvane_gpui::element_ids::{
    CONFLICT_OURS_ID, CONFLICTS_LEAVE_MODAL_SELECTOR, CONFLICTS_PANEL_SELECTOR, CONTEXT_CONFIRM_ID,
    CONTEXT_SLUG_DELETE_TAG, DISCARD_CANCEL_ID, OPERATION_CONFLICTS_SLUG, context_item_id,
    operation_button_id, ref_row_selector,
};
use gitvane_gpui::model::{
    ConflictScope, ConflictSide, ConflictsModel, HunkChoice, OperationRefusal,
};
use gitvane_gpui::quit::QuitApplication;
use gitvane_gpui::shortcuts::CloseTab;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use shared_types::{
    ConflictBlob, ConflictEditor, ConflictEditorHunk, ConflictHunk, ConflictOutsideLine,
    MergeConflict,
};
use tokio::runtime::Runtime;

use crate::{click_support, git_fixture, repository_mount, support};

const CONFLICTED_FILE: &str = "shared.txt";
const UNRELATED_TAG: &str = "unrelated";

fn blob(content: &[u8]) -> ConflictBlob {
    ConflictBlob { oid: "oid".to_owned(), mode: 0o100644, content: content.to_vec() }
}

fn hunk(ours_bytes: &[u8], theirs_bytes: &[u8]) -> ConflictHunk {
    ConflictHunk {
        ancestor: None,
        ours: ours_bytes.to_vec(),
        theirs: theirs_bytes.to_vec(),
        ours_start: 0,
        ours_end: 0,
        theirs_start: 0,
        theirs_end: 0,
        marker_start_line: 0,
        marker_end_line: 0,
        ours_label: String::new(),
        theirs_label: String::new(),
    }
}

fn fixture_conflict(
    hunks: Vec<ConflictHunk>,
    base: &[u8],
    ranges: Vec<(usize, usize)>,
) -> MergeConflict {
    let editor_hunks = ranges
        .iter()
        .map(|(start, end)| ConflictEditorHunk { start_line: *start, end_line: *end })
        .collect();
    let line_count = base.iter().filter(|byte| **byte == b'\n').count() + 1;
    MergeConflict {
        workdir_oid: None,
        path: "file.txt".to_owned(),
        ancestor: None,
        ours: Some(blob(base)),
        theirs: Some(blob(base)),
        hunks,
        editor: Some(ConflictEditor {
            content: base.to_vec(),
            hunks: editor_hunks,
            ours_provenance: vec![ConflictOutsideLine::Common; line_count],
            theirs_provenance: vec![ConflictOutsideLine::Common; line_count],
        }),
    }
}

fn model_of(conflict: MergeConflict) -> ConflictsModel {
    ConflictsModel::new(ConflictScope::Repository, &[conflict])
}

#[test]
fn both_and_neither_join_bytes_exactly_across_crlf() {
    let base = b"context\r\nH0_OURS\r\nH1_OURS\r\n";
    let conflict = fixture_conflict(
        vec![hunk(b"H0_OURS\r\n", b"H0_THEIRS\r\n"), hunk(b"H1_OURS\r\n", b"H1_THEIRS\r\n")],
        base,
        vec![(1, 2), (2, 3)],
    );
    let mut model = model_of(conflict);
    assert!(model.choose_hunk(0, HunkChoice::Neither));
    assert!(model.choose_hunk(1, HunkChoice::Both(ConflictSide::Theirs)));
    let file = model.selected().expect("selected file");
    let editor = file.editor.as_ref().expect("editor present");
    assert_eq!(editor.text(), "context\r\nH1_THEIRS\r\nH1_OURS\r\n");
    assert!(file.is_resolved());
    let resolutions = model.resolutions().expect("fully resolved file resolves");
    assert_eq!(resolutions.len(), 1);
}

#[test]
fn an_open_block_is_never_counted_as_solved_or_applied() {
    let base = b"ctx\nH0_OURS\nH1_OURS\n";
    let conflict = fixture_conflict(
        vec![hunk(b"H0_OURS\n", b"H0_THEIRS\n"), hunk(b"H1_OURS\n", b"H1_THEIRS\n")],
        base,
        vec![(1, 2), (2, 3)],
    );
    let mut model = model_of(conflict);
    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Ours)));
    let file = model.selected().expect("selected file");
    assert!(!file.is_resolved());
    assert_eq!(model.resolutions().unwrap_err(), OperationRefusal::Unresolved);
}

#[test]
fn undo_after_a_hand_edit_restores_the_structured_choice_underneath_it() {
    let base = b"ctx\nOURS_LINE\n";
    let conflict =
        fixture_conflict(vec![hunk(b"OURS_LINE\n", b"THEIRS_LINE\n")], base, vec![(1, 2)]);
    let mut model = model_of(conflict);
    let default_text = model.selected().unwrap().editor.as_ref().unwrap().text();
    assert_eq!(default_text, "ctx\nOURS_LINE\n");

    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    let theirs_text = model.selected().unwrap().editor.as_ref().unwrap().text();
    assert_eq!(theirs_text, "ctx\nTHEIRS_LINE\n");

    assert!(model.edit_result("ctx\nHAND_EDIT\n".to_owned()));
    assert_eq!(model.selected().unwrap().editor.as_ref().unwrap().text(), "ctx\nHAND_EDIT\n");

    assert!(model.undo());
    assert_eq!(model.selected().unwrap().editor.as_ref().unwrap().text(), theirs_text);

    assert!(model.can_redo());
    assert!(model.redo());
    assert_eq!(model.selected().unwrap().editor.as_ref().unwrap().text(), "ctx\nHAND_EDIT\n");

    assert!(model.undo());
    assert!(model.undo());
    assert_eq!(model.selected().unwrap().editor.as_ref().unwrap().text(), default_text);
    assert!(!model.can_undo());
}

#[test]
fn an_edit_that_fits_beside_a_block_leaves_the_block_open() {
    let conflict = fixture_conflict(vec![hunk(b"}\nx\n", b"T\n")], b"a\n}\n}\nx\n", vec![(2, 4)]);
    let mut model = model_of(conflict);
    assert!(model.edit_result("a\n}\nx\n".to_owned()));
    assert!(!model.selected().expect("selected file").is_resolved());
    assert_eq!(model.resolutions().unwrap_err(), OperationRefusal::Unresolved);

    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    assert_eq!(model.selected().unwrap().editor.as_ref().unwrap().text(), "a\nT\n");
}

fn mount_with_a_choice<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
) -> (Entity<AppShell>, Entity<DashboardView>, &'a mut VisualTestContext) {
    let repository = repository_mount::init_repository(root);
    let write = |body: &str| {
        let files = [(CONFLICTED_FILE.to_owned(), format!("{body}\n"))];
        repository_mount::commit_files(&repository, &files, body);
    };
    write("base");
    git_fixture::git(&repository, &["checkout", "--quiet", "-b", "topic"]);
    write("theirs");
    git_fixture::git(&repository, &["checkout", "--quiet", "-"]);
    write("ours");
    git_fixture::git(&repository, &["tag", UNRELATED_TAG]);
    let merge = test_support::isolated_git_command(&repository)
        .args(["merge", "topic"])
        .output()
        .expect("merge");
    assert!(!merge.status.success(), "the merge must stop on the conflict");

    let (shell, dashboard, window) = repository_mount::mount(cx, tokio, root);
    let open_conflicts = operation_button_id(OPERATION_CONFLICTS_SLUG).to_string();
    repository_mount::wait_until(window, "the conflicts button never rendered", |window| {
        support::bounds(window, open_conflicts.clone()).is_some()
    });
    click_support::click(window, open_conflicts);
    repository_mount::wait_until(window, "the conflicts never opened", |window| {
        support::bounds(window, CONFLICT_OURS_ID.to_owned()).is_some()
    });
    click_support::click(window, CONFLICT_OURS_ID.to_owned());
    support::redraw(window);
    (shell, dashboard, window)
}

#[test]
fn conflict_choices_survive_an_unrelated_finished_operation() {
    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, dashboard, window) = mount_with_a_choice(&mut cx, &tokio, root.path());

    let tag_row = ref_row_selector(&format!("tag:{UNRELATED_TAG}"));
    repository_mount::wait_until(window, "the tag row never rendered", |window| {
        support::bounds(window, tag_row.clone()).is_some()
    });
    let tag = support::bounds(window, tag_row).expect("tag row");
    window.simulate_mouse_down(tag.center(), MouseButton::Right, Modifiers::none());
    support::redraw(window);
    click_support::click(window, context_item_id(CONTEXT_SLUG_DELETE_TAG).to_string());
    support::redraw(window);
    click_support::click(window, CONTEXT_CONFIRM_ID.to_owned());
    repository_mount::wait_until(window, "the tag was never deleted", |window| {
        dashboard.read_with(&*window, |dashboard, cx| {
            let jobs = dashboard.jobs().read(cx);
            let deleted = jobs.finished().iter().any(|job| &*job.label == JOB_CONTEXT_DELETE);
            deleted && jobs.active_count() == 0
        })
    });
    assert!(support::bounds(window, CONFLICTS_PANEL_SELECTOR.to_owned()).is_some());

    window.dispatch_action(CloseTab);
    support::redraw(window);
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_some());
}

#[test]
fn closing_a_tab_or_quitting_with_conflict_choices_asks_first() {
    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = mount_with_a_choice(&mut cx, &tokio, root.path());
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_none());

    window.dispatch_action(CloseTab);
    support::redraw(window);
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, CONFLICTS_PANEL_SELECTOR.to_owned()).is_some());
    assert!(shell.read_with(&*window, |shell, _| shell.repository_view().is_some()));

    click_support::click(window, DISCARD_CANCEL_ID.to_owned());
    support::redraw(window);
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_none());

    window.dispatch_action(QuitApplication);
    support::redraw(window);
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_some());
}

#[test]
fn a_pick_refuses_a_border_crossing_edit_and_keeps_other_block_edits() {
    let conflict = fixture_conflict(
        vec![hunk(b"FIRST\n", b"THEIRS_FIRST\n"), hunk(b"SECOND\n", b"THEIRS_SECOND\n")],
        b"before\nFIRST\nbetween\nSECOND\nafter\n",
        vec![(1, 2), (3, 4)],
    );
    let mut model = model_of(conflict.clone());
    assert!(model.edit_result("before\nFIRST\nbetween\nHAND_SECOND\nafter\n".to_owned()));
    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    let edited = "before\nTHEIRS_FIRST\nbetween\nHAND_SECOND\nafter\n";
    assert_eq!(model.selected().unwrap().editor.as_ref().unwrap().text(), edited);
    let crossing = "BORDER_AND_FIRST\nbetween\nHAND_SECOND\nafter\n";
    assert!(model.edit_result(crossing.to_owned()));
    let mut reread = model_of(conflict);
    reread.carry_choices(&model);
    assert!(!reread.can_undo());
    assert!(!reread.choose_hunk(0, HunkChoice::Side(ConflictSide::Ours)));
    assert_eq!(reread.selected().unwrap().editor.as_ref().unwrap().text(), crossing);
    assert!(reread.choose_hunk(1, HunkChoice::Side(ConflictSide::Theirs)));
    assert_eq!(
        reread.selected().unwrap().editor.as_ref().unwrap().text(),
        "BORDER_AND_FIRST\nbetween\nTHEIRS_SECOND\nafter\n"
    );
}
