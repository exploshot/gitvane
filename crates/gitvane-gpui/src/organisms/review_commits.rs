use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, div, px, rgb};
use gpui_base::v_flex;
use shared_types::CommitNode;

use super::review_side_pane::check_badge;
use crate::atoms::{RunOpen, agent_mark, meta_text, press, pressable, scrolled_rows, virtual_list};
use crate::copy;
use crate::element_ids::{
    KEY_DOWN, KEY_ENTER, KEY_UP, REVIEW_COMMITS_ALL_ID, REVIEW_COMMITS_EMPTY_SELECTOR,
    REVIEW_COMMITS_LIST_ID, commit_agent_mark_id, review_commit_id,
};
use crate::model::{AgentMarks, ReviewCheck, short_oid, updated_ago};
use crate::molecules::{content_layout as layout, empty_state};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::theme;

pub struct CommitList<'a> {
    pub listed: Option<&'a [CommitNode]>,
    pub unsynced: bool,
    pub shown: Option<&'a str>,
    pub head: Option<&'a str>,
    pub checks: &'a [ReviewCheck],
    pub marks: &'a AgentMarks,
    pub open_run: RunOpen,
    pub scroll: &'a ScrollHandle,
    pub focus: &'a FocusHandle,
    pub cursor: Option<usize>,
    pub now_seconds: i64,
}

pub fn review_commits(props: &CommitList<'_>, on_action: &ReviewHandler) -> Div {
    let keys = Rc::clone(on_action);
    let pane = v_flex()
        .flex_1()
        .min_h_0()
        .track_focus(props.focus)
        .focus_visible(|style| style.shadow(vec![theme::focus_ring_shadow()]))
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            let action = match event.keystroke.key.as_str() {
                KEY_UP => ReviewAction::MoveCommitCursor(-1),
                KEY_DOWN => ReviewAction::MoveCommitCursor(1),
                KEY_ENTER => ReviewAction::OpenCursorCommit,
                _ => return,
            };
            cx.stop_propagation();
            keys(action, cx);
        })
        .child(all_changes(props.shown.is_none(), on_action));
    match props.listed {
        None => pane.child(empty_state(
            if props.unsynced {
                copy::REVIEW_COMMITS_UNSYNCED
            } else {
                copy::REVIEW_COMMITS_LOADING
            },
            None,
            REVIEW_COMMITS_EMPTY_SELECTOR,
        )),
        Some([]) => {
            pane.child(empty_state(copy::REVIEW_COMMITS_EMPTY, None, REVIEW_COMMITS_EMPTY_SELECTOR))
        }
        Some(commits) => pane.child(commit_list(props, commits, on_action)),
    }
}

fn selectable(row: Div, selected: bool) -> Div {
    row.px_3().when(selected, |row| row.bg(theme::palette().accent_bg.rgba()))
}

fn all_changes(selected: bool, on_action: &ReviewHandler) -> impl IntoElement {
    let handler = Rc::clone(on_action);
    pressable(
        selectable(div().py_1().child(copy::REVIEW_COMMITS_ALL), selected),
        REVIEW_COMMITS_ALL_ID,
        press(move |_, _, cx| handler(ReviewAction::ShowAllChanges, cx)),
    )
}

fn commit_list(
    props: &CommitList<'_>,
    commits: &[CommitNode],
    on_action: &ReviewHandler,
) -> AnyElement {
    let height = theme::sized(theme::REVIEW_COMMIT_ROW_HEIGHT_PX);
    let window = scrolled_rows(props.scroll, commits.len(), height);
    let rows = window
        .clone()
        .filter_map(|index| {
            commits.get(index).map(|commit| commit_row(props, index, commit, on_action))
        })
        .collect();
    virtual_list(REVIEW_COMMITS_LIST_ID, props.scroll, commits.len(), window, height, rows)
        .flex_1()
        .min_h_0()
        .into_any_element()
}

fn commit_row(
    props: &CommitList<'_>,
    index: usize,
    commit: &CommitNode,
    on_action: &ReviewHandler,
) -> AnyElement {
    let mark = props.marks.mark(&commit.sha).map(|mark| {
        let (run, open) = (mark.run, Rc::clone(&props.open_run));
        agent_mark(commit_agent_mark_id(&commit.sha), mark.hint.clone(), move |cx| open(run, cx))
    });
    let checks = (props.head == Some(commit.sha.as_str()))
        .then(|| props.checks.iter().map(|check| check.state).min())
        .flatten()
        .map(check_badge);
    let by = format!(
        "{} {} {}",
        short_oid(&commit.sha),
        commit.author.name,
        updated_ago(props.now_seconds, commit.author.timestamp)
    );
    let row = v_flex()
        .h(px(theme::sized(theme::REVIEW_COMMIT_ROW_HEIGHT_PX)))
        .justify_center()
        .child(
            layout::inline(layout::COMPACT)
                .children(mark)
                .child(
                    layout::flexible().truncate().child(SharedString::from(commit.summary.clone())),
                )
                .children(checks),
        )
        .child(meta_text(by).truncate());
    let handler = Rc::clone(on_action);
    let row =
        row.when(props.cursor == Some(index), |row| row.bg(rgb(theme::palette().surface_raised)));
    pressable(
        selectable(row, props.shown == Some(commit.sha.as_str())),
        review_commit_id(index),
        press(move |_, _, cx| handler(ReviewAction::ShowCommit(index), cx)),
    )
    .into_any_element()
}
