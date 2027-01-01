use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gitvane_gpui::element_ids::{
    AGENTS_OPEN_ID, BISECT_BAD_BUTTON_ID, BISECT_BAR_SELECTOR, BISECT_GOOD_BUTTON_ID,
    BRANCH_SWITCHER_ID, CI_OPEN_ID, CONFLICT_LINE_PICKER_SECTION_SELECTOR, CONFLICT_OURS_ID,
    CONFLICT_PANE_OURS_SLUG, CONFLICT_PANE_THEIRS_SLUG, CONFLICTS_LEAVE_MODAL_SELECTOR,
    CONFLICTS_PANEL_SELECTOR, CONFLICTS_SUBMIT_ID, DEPENDENCIES_OPEN_ID, DISCARD_CANCEL_ID,
    DISCARD_CONFIRM_ID, INSIGHTS_OPEN_ID, ISSUES_BUTTON_ID, OPERATION_CONFLICTS_SLUG,
    OPERATION_CONTINUE_SLUG, REMOTES_SWITCHER_ID, REPO_PR_OPEN_ID, REPOSITORY_REDO_ID,
    REPOSITORY_SWITCHER_ID, REPOSITORY_TOOLBAR_SELECTOR, REPOSITORY_UNDO_ID, STACK_TOGGLE_ID,
    STATE_MENU_ID, TERMINAL_CLOSE_TAB_CONFIRMATION, TERMINAL_FOOTER_TOGGLE_ID, VIEW_HISTORY_ID,
    VIEW_MENU_ID, command_options_id, command_run_id, conflict_hunk_line_id,
    conflict_pick_lines_selector, operation_button_id, toolbar_action_id,
};
use gitvane_gpui::model::{
    CommandKind, ConflictScope, ConflictSide, ConflictsModel, HunkChoice, OperationRefusal,
    PaneText, ToolbarAction, ToolbarMenu,
};
use gitvane_gpui::quit::QuitApplication;
use gitvane_gpui::shortcuts::CloseTab;
use gitvane_gpui::theme::{CONFLICT_CHOICES_DEBOUNCE, CONTROL_H_LG_PX, WINDOW_MIN_WIDTH_PX};
use gitvane_gpui::views::AppShell;
use gitvane_terminal::Session;
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use shared_types::{
    ConflictBlob, ConflictEditor, ConflictEditorHunk, ConflictHunk, ConflictOutsideLine,
    ConflictResolutionChoice, DiffLineOrigin, MergeConflict,
};
use tokio::runtime::Runtime;

use crate::terminal_panel::run_until_busy;
use crate::{click_support, git_fixture, repository_mount, support};

const CONFLICTED_FILE: &str = "shared.txt";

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
        side_labels: [None, None],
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
        sides_only: None,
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
) -> (Entity<AppShell>, &'a mut VisualTestContext) {
    mount_with_a_named_branch(cx, tokio, root, "topic")
}

fn mount_with_a_named_branch<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
    branch: &str,
) -> (Entity<AppShell>, &'a mut VisualTestContext) {
    mount_with_a_conflicting_line(cx, tokio, root, branch, "ours", "theirs")
}

fn mount_with_a_conflicting_line<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
    branch: &str,
    ours_line: &str,
    theirs_line: &str,
) -> (Entity<AppShell>, &'a mut VisualTestContext) {
    stop_a_merge_on_a_conflict(root, branch, ours_line, theirs_line);
    let (shell, _, window) = repository_mount::mount(cx, tokio, root);
    choose_ours(window);
    (shell, window)
}

fn stop_a_merge_on_a_conflict(root: &Path, branch: &str, ours_line: &str, theirs_line: &str) {
    stop_a_merge_in(&repository_mount::init_repository(root), branch, ours_line, theirs_line);
}

fn stop_a_merge_in(repository: &Path, branch: &str, ours_line: &str, theirs_line: &str) {
    let write = |body: &str| {
        let files = [(CONFLICTED_FILE.to_owned(), format!("{body}\n{}", "same\n".repeat(200)))];
        repository_mount::commit_files(repository, &files, "line");
    };
    write("base");
    git_fixture::git(repository, &["checkout", "--quiet", "-b", branch]);
    write(theirs_line);
    git_fixture::git(repository, &["checkout", "--quiet", "-"]);
    write(ours_line);
    let merge = test_support::isolated_git_command(repository)
        .args(["merge", branch])
        .output()
        .expect("merge");
    assert!(!merge.status.success(), "the merge must stop on the conflict");
}

fn choose_ours(window: &mut VisualTestContext) {
    let open_conflicts = operation_button_id(OPERATION_CONFLICTS_SLUG).to_string();
    repository_mount::wait_until(window, "the stopped merge never rendered", |window| {
        support::bounds(window, STATE_MENU_ID.to_owned()).is_some()
            || support::bounds(window, open_conflicts.clone()).is_some()
    });
    if support::bounds(window, open_conflicts.clone()).is_none() {
        click_support::click(window, STATE_MENU_ID.to_owned());
    }
    repository_mount::wait_until(window, "the conflicts button never rendered", |window| {
        support::bounds(window, open_conflicts.clone()).is_some()
    });
    click_support::click(window, open_conflicts);
    repository_mount::wait_until(window, "the conflicts never opened", |window| {
        support::bounds(window, CONFLICT_OURS_ID.to_owned()).is_some()
    });
    click_support::click(window, CONFLICT_OURS_ID.to_owned());
    support::redraw(window);
}

const MERGED_VIEW: &[u8] = b"a\nours\nfrom-theirs\n";

fn one_sided_merge() -> MergeConflict {
    let mut only = hunk(b"ours\n", b"theirs\n");
    only.ancestor = Some(b"base\n".to_vec());
    (only.ours_start, only.ours_end) = (1, 2);
    (only.theirs_start, only.theirs_end) = (1, 2);
    let mut conflict = fixture_conflict(vec![only], MERGED_VIEW, vec![(1, 2)]);
    conflict.ancestor = Some(blob(b"a\nbase\nold\n"));
    conflict.ours = Some(blob(b"a\nours\nold\n"));
    conflict.theirs = Some(blob(b"a\ntheirs\nfrom-theirs\n"));
    conflict
}

fn texts(pane: &PaneText) -> Vec<&str> {
    match pane {
        PaneText::Lines(lines) => lines.iter().map(|line| line.text.as_str()).collect(),
        PaneText::Binary | PaneText::Absent => Vec::new(),
    }
}

fn written(model: &ConflictsModel) -> ConflictResolutionChoice {
    let mut resolutions = model.resolutions().expect("resolved");
    assert_eq!(resolutions.len(), 1);
    resolutions.remove(0).choice
}

#[test]
fn verified_hunks_show_and_take_one_hunk_and_keep_the_merged_lines() {
    let mut model = model_of(one_sided_merge());
    let file = model.selected().expect("file");
    assert!(!file.unverified);
    assert_eq!(texts(file.shown(ConflictSide::Ours)), ["ours"]);
    assert_eq!(texts(file.shown(ConflictSide::Theirs)), ["theirs"]);
    assert_eq!(texts(file.shown_ancestor()), ["base"]);

    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    assert!(matches!(
        written(&model),
        ConflictResolutionChoice::Merged { content } if content == b"a\ntheirs\nfrom-theirs\n"
    ));

    assert!(model.choose(ConflictSide::Theirs));
    assert!(matches!(written(&model), ConflictResolutionChoice::Theirs));
    let whole = model.selected().and_then(|file| file.result()).expect("whole side");
    assert_eq!(texts(whole), ["a", "theirs", "from-theirs"]);
}

#[test]
fn unverified_hunks_show_the_whole_side_files() {
    let mut conflict = one_sided_merge();
    conflict.editor = None;
    let mut second = conflict.hunks[0].clone();
    (second.ours_start, second.ours_end) = (7, 9);
    conflict.hunks.push(second);
    let model = model_of(conflict);
    let file = model.selected().expect("file");
    assert!(file.unverified);
    assert_eq!(file.hunk_position(), None);
    assert_eq!(texts(file.shown(ConflictSide::Ours)), ["a", "ours", "old"]);
    assert_eq!(texts(file.shown(ConflictSide::Theirs)), ["a", "theirs", "from-theirs"]);
    assert_eq!(texts(file.shown_ancestor()), ["a", "base", "old"]);
    for side in [ConflictSide::Ours, ConflictSide::Theirs] {
        assert!(matches!(
            file.shown(side),
            PaneText::Lines(lines)
                if lines.iter().all(|line| line.origin == DiffLineOrigin::Context)
        ));
    }
}

fn last_hunk_merge(line_end: &str, ours_end: &str, theirs_end: &str) -> MergeConflict {
    let merged = format!("a{line_end}ours{line_end}");
    let ours = format!("ours{line_end}");
    let theirs = format!("theirs{line_end}");
    let mut conflict = fixture_conflict(
        vec![hunk(ours.as_bytes(), theirs.as_bytes())],
        merged.as_bytes(),
        vec![(1, 2)],
    );
    conflict.ours = Some(blob(format!("a\nours{ours_end}").as_bytes()));
    conflict.theirs = Some(blob(format!("a\ntheirs{theirs_end}").as_bytes()));
    conflict
}

#[test]
fn a_hunk_take_at_the_file_end_writes_the_final_newline_of_the_side_written_last() {
    for line_end in ["\n", "\r\n"] {
        for (ours_end, theirs_end) in [("\n", "\n"), ("\n", ""), ("", "\n"), ("", "")] {
            let last = |end: &str| if end.is_empty() { "" } else { line_end };
            let (ours_last, theirs_last) = (last(ours_end), last(theirs_end));
            for (choice, expected) in [
                (HunkChoice::Side(ConflictSide::Ours), format!("ours{ours_last}")),
                (HunkChoice::Side(ConflictSide::Theirs), format!("theirs{theirs_last}")),
                (
                    HunkChoice::Both(ConflictSide::Ours),
                    format!("ours{line_end}theirs{theirs_last}"),
                ),
                (
                    HunkChoice::Both(ConflictSide::Theirs),
                    format!("theirs{line_end}ours{ours_last}"),
                ),
            ] {
                let mut model = model_of(last_hunk_merge(line_end, ours_end, theirs_end));
                assert!(model.choose_hunk(0, choice.clone()));
                let expected = format!("a{line_end}{expected}").into_bytes();
                assert!(
                    matches!(
                        written(&model),
                        ConflictResolutionChoice::Merged { content } if content == expected
                    ),
                    "{choice:?} {line_end:?} ours {ours_end:?} theirs {theirs_end:?}"
                );
            }
        }
    }
}

#[test]
fn closing_a_tab_or_quitting_with_conflict_choices_asks_first() {
    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, window) = mount_with_a_choice(&mut cx, &tokio, root.path());
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_none());
    let apply = support::bounds(window, CONFLICTS_SUBMIT_ID.to_owned()).expect("apply button");
    let visible = window.update(|window, _| window.viewport_size().height);
    assert!(apply.bottom() < visible, "a long file must not push the actions out of the window");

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

#[derive(Clone, Copy, PartialEq)]
enum Halted {
    Nothing,
    Merge,
    Bisect,
}

#[test]
fn every_toolbar_control_stays_inside_the_window_beside_long_names() {
    const HEIGHT_PX: f32 = 900.0;
    const TABS_FROM_WIDTH_PX: f32 = 1430.0;
    const TABS_BESIDE_STATE_FROM_WIDTH_PX: f32 = 1510.0;
    const SMALL_WIDTH_PX: f32 = 1000.0;
    const MIDDLE_WIDTH_PX: f32 = 1280.0;
    const WIDE_WIDTH_PX: f32 = 1890.0;
    const FULL_HD_WIDTH_PX: f32 = 1920.0;
    const LONG_DIRECTORY: &str = "a-repository-name-that-is-forty-long-abc";
    const LONG_BRANCH: &str = "a-current-branch-name-forty-characters-x";

    let widths = [
        WINDOW_MIN_WIDTH_PX,
        SMALL_WIDTH_PX,
        MIDDLE_WIDTH_PX,
        TABS_FROM_WIDTH_PX,
        TABS_BESIDE_STATE_FROM_WIDTH_PX,
        WIDE_WIDTH_PX,
        FULL_HD_WIDTH_PX,
    ];
    let mut checked = 0;
    for halted in [Halted::Nothing, Halted::Merge, Halted::Bisect] {
        let root = tempfile::tempdir().expect("root");
        let tokio = Runtime::new().expect("tokio runtime");
        let mut cx = TestAppContext::single();
        cx.executor().allow_parking();
        let repository = repository_mount::init_repository_named(root.path(), LONG_DIRECTORY);
        git_fixture::git(&repository, &["checkout", "--quiet", "-b", LONG_BRANCH]);
        match halted {
            Halted::Merge => stop_a_merge_in(&repository, "theirs", "ours", "theirs"),
            Halted::Nothing | Halted::Bisect => {
                for line in ["first", "second", "third"] {
                    let files = [(CONFLICTED_FILE.to_owned(), line.to_owned())];
                    repository_mount::commit_files(&repository, &files, line);
                }
            }
        }
        if halted == Halted::Bisect {
            git_fixture::git(&repository, &["bisect", "start", "HEAD", "HEAD~2"]);
        }
        let (_shell, window, _) =
            repository_mount::mount_directory(&mut cx, &tokio, root.path(), LONG_DIRECTORY);
        let ready = match halted {
            Halted::Nothing => REMOTES_SWITCHER_ID.to_owned(),
            Halted::Merge => operation_button_id(OPERATION_CONTINUE_SLUG).to_string(),
            Halted::Bisect => BISECT_BAR_SELECTOR.to_owned(),
        };
        repository_mount::wait_until(window, "the toolbar never settled", |window| {
            support::bounds(window, ready.clone()).is_some()
        });

        for width in widths {
            window.simulate_resize(size(px(width), px(HEIGHT_PX)));
            support::redraw(window);
            let row = support::bounds(window, REPOSITORY_TOOLBAR_SELECTOR.to_owned()).expect("row");
            assert_eq!(row.size.height, px(CONTROL_H_LG_PX), "height at {width}");
            let tabs_from = match halted {
                Halted::Nothing => TABS_FROM_WIDTH_PX,
                Halted::Merge | Halted::Bisect => TABS_BESIDE_STATE_FROM_WIDTH_PX,
            };
            let full = width >= tabs_from;
            let history_folded = halted != Halted::Nothing
                && [WINDOW_MIN_WIDTH_PX, SMALL_WIDTH_PX, TABS_BESIDE_STATE_FROM_WIDTH_PX]
                    .contains(&width);
            let shown: Vec<_> = toolbar_controls(full, halted, history_folded)
                .into_iter()
                .map(|id| {
                    let found = support::bounds(window, id.clone());
                    (found.unwrap_or_else(|| panic!("{id} missing at {width}")), id)
                })
                .collect();
            for (index, (bounds, id)) in shown.iter().enumerate() {
                assert!(
                    bounds.left() >= row.left() && bounds.right() <= row.right().min(px(width)),
                    "{id} {bounds:?} leaves the row {row:?} at {width}"
                );
                for (other, other_id) in &shown[index + 1..] {
                    assert!(
                        bounds.right() <= other.left() || other.right() <= bounds.left(),
                        "{id} {bounds:?} overlaps {other_id} {other:?} at {width}"
                    );
                }
            }
            checked += shown.len();
        }
    }
    let without_state = 14 + 14 + 14 + 24 + 24 + 24 + 24;
    let beside_merge = 14 + 14 + 16 + 16 + 24 + 26 + 26;
    let beside_bisect = 15 + 15 + 17 + 17 + 25 + 27 + 27;
    assert_eq!(checked, without_state + beside_merge + beside_bisect);
}

fn toolbar_controls(full: bool, halted: Halted, history_folded: bool) -> Vec<String> {
    let mut ids: Vec<String> = [REPOSITORY_SWITCHER_ID, BRANCH_SWITCHER_ID, REMOTES_SWITCHER_ID]
        .map(str::to_owned)
        .to_vec();
    let actions = [
        ToolbarAction::Refresh.slug(),
        ToolbarAction::Commit.slug(),
        ToolbarAction::Branch.slug(),
        ToolbarMenu::Branch.slug(),
        ToolbarAction::Settings.slug(),
    ];
    ids.extend(actions.map(|slug| toolbar_action_id(slug).to_string()));
    if full {
        let views = [
            VIEW_HISTORY_ID,
            REPO_PR_OPEN_ID,
            STACK_TOGGLE_ID,
            CI_OPEN_ID,
            ISSUES_BUTTON_ID,
            INSIGHTS_OPEN_ID,
            DEPENDENCIES_OPEN_ID,
            AGENTS_OPEN_ID,
        ];
        ids.extend(views.map(str::to_owned));
        for kind in CommandKind::ALL {
            ids.push(command_run_id(kind.slug()).to_string());
            ids.push(command_options_id(kind.slug()).to_string());
        }
    } else {
        ids.extend([VIEW_HISTORY_ID, VIEW_MENU_ID].map(str::to_owned));
        ids.push(command_run_id(CommandKind::Fetch.slug()).to_string());
        ids.push(toolbar_action_id(ToolbarMenu::Network.slug()).to_string());
    }
    if !history_folded {
        ids.extend([REPOSITORY_UNDO_ID, REPOSITORY_REDO_ID].map(str::to_owned));
    }
    match halted {
        Halted::Nothing => {}
        Halted::Merge => ids.extend([
            STATE_MENU_ID.to_owned(),
            operation_button_id(OPERATION_CONTINUE_SLUG).to_string(),
        ]),
        Halted::Bisect => ids.extend(
            [STATE_MENU_ID, BISECT_GOOD_BUTTON_ID, BISECT_BAD_BUTTON_ID].map(str::to_owned),
        ),
    }
    ids
}

#[test]
fn the_pick_lines_box_stays_inside_its_column_in_a_narrow_window() {
    const NARROW_WINDOW_WIDTH_PX: f32 = 900.0;
    const NARROW_WINDOW_HEIGHT_PX: f32 = 900.0;
    const LONG_BRANCH_NAME: &str = "a-very-long-topic-branch-name-that-does-not-fit-the-column";

    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, window) =
        mount_with_a_named_branch(&mut cx, &tokio, root.path(), LONG_BRANCH_NAME);
    window.simulate_resize(size(px(NARROW_WINDOW_WIDTH_PX), px(NARROW_WINDOW_HEIGHT_PX)));
    support::redraw(window);

    let section = support::bounds(window, CONFLICT_LINE_PICKER_SECTION_SELECTOR.to_owned())
        .expect("line picker section never rendered");
    for slug in [CONFLICT_PANE_OURS_SLUG, CONFLICT_PANE_THEIRS_SLUG] {
        let selector = conflict_pick_lines_selector(slug);
        let pick_lines = support::bounds(window, selector).expect("pick lines box");
        assert!(
            pick_lines.right() <= section.right(),
            "{slug} box right edge {:?} escapes its column right edge {:?}",
            pick_lines.right(),
            section.right()
        );
    }
}

#[test]
fn a_long_conflicting_lines_text_ends_inside_the_buttons_padding() {
    const LONG_LINE: &str = "this-is-a-single-very-long-conflicting-line-that-does-not-fit-the-pick-lines-column-and-keeps-going-for-a-lot-longer-than-that-column-could-ever-be";

    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, window) =
        mount_with_a_conflicting_line(&mut cx, &tokio, root.path(), "topic", LONG_LINE, "theirs");

    let section = support::bounds(window, CONFLICT_LINE_PICKER_SECTION_SELECTOR.to_owned())
        .expect("line picker section never rendered");
    let button_selector = conflict_hunk_line_id(0, CONFLICT_PANE_OURS_SLUG, 0).to_string();
    let line_button = support::bounds(window, button_selector.clone())
        .expect("the long line button never rendered");
    let label_selector = format!("{button_selector}-label");
    let label =
        support::bounds(window, label_selector).expect("the long line label never rendered");

    assert!(
        line_button.right() <= section.right(),
        "the long line button right edge {:?} escapes its column right edge {:?}",
        line_button.right(),
        section.right()
    );
    assert!(
        label.right() < line_button.right(),
        "the label right edge {:?} must end before the button's own right edge {:?} \
         to leave its padding visible",
        label.right(),
        line_button.right()
    );
}

#[test]
fn a_changed_file_keeps_unchanged_hunk_choices_and_is_named() {
    let conflict = |second_theirs: &[u8]| {
        let ranges = [(1, 2), (3, 4)];
        let mut hunks = vec![hunk(b"FIRST\n", b"THEIRS_FIRST\n"), hunk(b"SECOND\n", second_theirs)];
        for (hunk, (start, end)) in hunks.iter_mut().zip(ranges) {
            (hunk.ours_start, hunk.ours_end) = (start, end);
            (hunk.theirs_start, hunk.theirs_end) = (start, end);
        }
        let mut conflict =
            fixture_conflict(hunks, b"before\nFIRST\nbetween\nSECOND\nafter\n", ranges.to_vec());
        let theirs = [&b"before\nTHEIRS_FIRST\nbetween\n"[..], second_theirs, b"after\n"].concat();
        conflict.theirs = Some(blob(&theirs));
        conflict
    };
    let mut model = model_of(conflict(b"THEIRS_SECOND\n"));
    assert!(model.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    assert!(model.choose_hunk(1, HunkChoice::Side(ConflictSide::Theirs)));
    let mut changed = conflict(b"REWRITTEN\n");
    changed.workdir_oid = Some("changed".to_owned());
    let mut reread = model_of(changed);
    assert_eq!(reread.carry_choices(&model), vec!["file.txt".to_owned()]);
    let text = reread.selected().unwrap().editor.as_ref().unwrap().text();
    assert!(text.contains("THEIRS_FIRST") && !text.contains("REWRITTEN"));
}

#[test]
fn leaving_with_conflict_choices_goes_on_after_the_yes() {
    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, window) = mount_with_a_choice(&mut cx, &tokio, root.path());

    window.dispatch_action(CloseTab);
    support::redraw(window);
    click_support::click(window, DISCARD_CONFIRM_ID.to_owned());
    support::redraw(window);
    assert!(shell.read_with(&*window, |shell, _| shell.repository_view().is_none()));
}

#[test]
fn a_yes_does_not_outlive_the_leaving_it_answered() {
    let root = tempfile::tempdir().expect("root");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    stop_a_merge_on_a_conflict(root.path(), "topic", "ours", "theirs");
    let tracker: Rc<RefCell<Vec<Session>>> = Rc::new(RefCell::new(Vec::new()));
    let (shell, _, window) = repository_mount::mount_with_terminal_sessions(
        &mut cx,
        &tokio,
        root.path(),
        Rc::clone(&tracker),
    );
    choose_ours(window);
    click_support::click(window, TERMINAL_FOOTER_TOGGLE_ID.to_owned());
    repository_mount::wait_until(window, "the terminal session was never tracked", |_window| {
        !tracker.borrow().is_empty()
    });
    let session = tracker.borrow()[0].clone();
    run_until_busy(&session, "sleep 3; exit 0");

    window.dispatch_action(CloseTab);
    support::redraw(window);
    click_support::click(window, DISCARD_CONFIRM_ID.to_owned());
    repository_mount::wait_until(window, "the busy question never appeared", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the program never ended the question", |window| {
        support::bounds(window, TERMINAL_CLOSE_TAB_CONFIRMATION.selector.to_owned()).is_none()
    });

    window.dispatch_action(CloseTab);
    support::redraw(window);
    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_some());
    assert!(shell.read_with(&*window, |shell, _| shell.repository_view().is_some()));
}

#[test]
fn lost_conflict_choices_name_the_first_files_and_count_the_rest() {
    let paths = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"].map(String::from);
    let step = gitvane_gpui::copy::conflict_choices_lost(&paths);
    assert!(step.starts_with("a.rs, b.rs, c.rs and 2 more changed on disk."), "{step}");
}

fn stop_a_stash_apply_on_a_conflict(root: &Path) -> std::path::PathBuf {
    let repository = repository_mount::init_repository(root);
    let write = |body: &str| {
        let files = [(CONFLICTED_FILE.to_owned(), format!("{body}\n"))];
        repository_mount::commit_files(&repository, &files, "line");
    };
    write("base");
    std::fs::write(repository.join(CONFLICTED_FILE), "stashed\n").expect("edit");
    git_fixture::git(&repository, &["stash"]);
    write("ours");
    let applied = test_support::isolated_git_command(&repository)
        .args(["stash", "apply"])
        .output()
        .expect("stash apply");
    assert!(!applied.status.success(), "the stash must conflict");
    repository
}

#[gpui::test]
fn conflicts_of_an_applied_stash_can_be_opened_without_an_operation(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tokio = Runtime::new().expect("tokio");
    let root = tempfile::tempdir().expect("temp");
    stop_a_stash_apply_on_a_conflict(root.path());

    let (_shell, _, window) = repository_mount::mount(cx, &tokio, root.path());

    choose_ours(window);
}

#[test]
fn kept_choices_come_back_in_a_newly_loaded_list() {
    let mut before = model_of(one_sided_merge());
    assert!(before.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    let kept = before.kept_choices().expect("kept").expect("a choice to keep");

    let mut after = model_of(one_sided_merge());
    after.restore_choices(&kept).expect("restored");

    assert_eq!(written(&after), written(&before));
}

#[test]
fn a_changed_side_drops_the_kept_choice() {
    let mut before = model_of(one_sided_merge());
    assert!(before.choose_hunk(0, HunkChoice::Side(ConflictSide::Theirs)));
    let kept = before.kept_choices().expect("kept").expect("a choice to keep");
    let changes: [fn(&mut MergeConflict); 3] = [
        |conflict| conflict.ancestor = Some(ConflictBlob { mode: 0o100755, ..blob(b"a\n") }),
        |conflict| conflict.ours = None,
        |conflict| conflict.theirs = Some(ConflictBlob { oid: "moved".to_owned(), ..blob(b"a\n") }),
    ];

    for change in changes {
        let mut conflict = one_sided_merge();
        change(&mut conflict);
        let mut after = model_of(conflict);
        after.restore_choices(&kept).expect("read");

        assert!(!after.has_choices());
        assert_eq!(after.kept_choices().expect("kept"), None);
    }
}

#[gpui::test]
fn kept_choices_are_gone_after_submit(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tokio = Runtime::new().expect("tokio");
    let root = tempfile::tempdir().expect("temp");
    stop_a_merge_on_a_conflict(root.path(), "other", "ours", "theirs");
    let (_shell, _, window, database) = repository_mount::mount_with_store(cx, &tokio, root.path());
    let repository = root
        .path()
        .join(repository_mount::REPOSITORY_DIRECTORY)
        .canonicalize()
        .expect("repository");
    let key = repository.to_str().expect("path");
    let kept = || store::get_conflict_choices(&database, key).expect("read");
    let pause = |window: &mut VisualTestContext| {
        window.executor().advance_clock(CONFLICT_CHOICES_DEBOUNCE);
    };

    choose_ours(window);
    repository_mount::wait_until(window, "the choice was never kept", |window| {
        pause(window);
        kept().is_some()
    });

    click_support::click(window, CONFLICTS_SUBMIT_ID.to_owned());
    repository_mount::wait_until(window, "the choice outlived the submit", |window| {
        pause(window);
        kept().is_none()
    });
}

#[gpui::test]
fn choices_of_a_stash_conflict_come_back_after_a_restart(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tokio = Runtime::new().expect("tokio");
    let root = tempfile::tempdir().expect("temp");
    let repository = stop_a_stash_apply_on_a_conflict(root.path());
    let (shell, _, window, database) = repository_mount::mount_with_store(cx, &tokio, root.path());
    let key = repository.canonicalize().expect("repository");
    let key = key.to_str().expect("path");
    let conflicts = engine_git::get_merge_conflicts(key).expect("conflicts");
    let mut stashed = ConflictsModel::new(ConflictScope::Stash("stash".to_owned()), &conflicts);
    assert!(stashed.choose(ConflictSide::Theirs));
    let kept = stashed.kept_choices().expect("kept");
    assert!(kept.is_some());
    store::put_conflict_choices(&database, key, kept).expect("kept before the restart");

    let open = operation_button_id(OPERATION_CONFLICTS_SLUG).to_string();
    repository_mount::wait_until(window, "the conflicts button never rendered", |window| {
        support::bounds(window, open.clone()).is_some()
    });
    click_support::click(window, open);
    repository_mount::wait_until(window, "the conflicts never opened", |window| {
        support::bounds(window, CONFLICT_OURS_ID.to_owned()).is_some()
    });
    window.dispatch_action(CloseTab);
    support::redraw(window);

    assert!(support::bounds(window, CONFLICTS_LEAVE_MODAL_SELECTOR.to_owned()).is_some());
    assert!(shell.read_with(&*window, |shell, _| shell.repository_view().is_some()));
}

#[gpui::test]
fn discarded_choices_are_gone_at_once_when_quitting(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tokio = Runtime::new().expect("tokio");
    let root = tempfile::tempdir().expect("temp");
    stop_a_merge_on_a_conflict(root.path(), "other", "ours", "theirs");
    let (_shell, _, window, database) = repository_mount::mount_with_store(cx, &tokio, root.path());
    let repository = root
        .path()
        .join(repository_mount::REPOSITORY_DIRECTORY)
        .canonicalize()
        .expect("repository");
    let key = repository.to_str().expect("path");
    let kept = || store::get_conflict_choices(&database, key).expect("read");
    choose_ours(window);
    repository_mount::wait_until(window, "the choice was never kept", |window| {
        window.executor().advance_clock(CONFLICT_CHOICES_DEBOUNCE);
        kept().is_some()
    });

    window.dispatch_action(QuitApplication);
    support::redraw(window);
    click_support::click(window, DISCARD_CONFIRM_ID.to_owned());

    repository_mount::wait_until(window, "the discarded choice waited for a pause", |_| {
        kept().is_none()
    });
}
