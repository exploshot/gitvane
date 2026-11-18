use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, action_click, back_action, badge, compact_button, heading,
    muted_text, progress_bar_indeterminate, skeleton_line, text_action,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_BACK_ID, REVIEW_COPY_OID_ID, REVIEW_DESCRIPTION_ID, REVIEW_FILES_EMPTY_SELECTOR,
    REVIEW_FRAME_SELECTOR, REVIEW_HEADER_SELECTOR, REVIEW_LOADING_SELECTOR, REVIEW_NEXT_FILE_ID,
    REVIEW_NOTICE_SELECTOR, REVIEW_OPEN_PROVIDER_ID, REVIEW_PREVIOUS_FILE_ID, REVIEW_REFRESH_ID,
    REVIEW_ROOT_SELECTOR, REVIEW_SELECT_FILE_SELECTOR, REVIEW_TREE_SELECTOR,
    REVIEW_UNAVAILABLE_SELECTOR, REVIEW_VERDICT_PREFIX, review_directory_id, review_file_id,
};
use crate::model::{PillView, ReviewAvailability, ReviewHeader, ReviewRow, ReviewVerdict};
use crate::molecules::{
    VerdictControl, changed_file_row, directory_row, empty_state, review_actions,
};
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewAction {
    Back,
    Refresh,
    OpenProvider,
    CopyOid,
    ToggleDescription,
    SelectFile(usize),
    ToggleDirectory(String),
    PreviousFile,
    NextFile,
    DiffHunk { forward: bool },
    OpenSubmit(ReviewVerdict),
    SubmitReview,
    CancelSubmit,
}

pub type ReviewHandler = ActionHandler<ReviewAction>;

pub struct ReviewWorkspace<'a> {
    pub header: Option<&'a ReviewHeader>,
    pub title: SharedString,
    pub state: Option<&'a PillView>,
    pub availability: ReviewAvailability,
    pub description_open: bool,
    pub rows: &'a [ReviewRow],
    pub file_count: usize,
    pub files_empty: bool,
    pub selected: Option<usize>,
    pub truncated: bool,
    pub notice: Option<&'static str>,
    pub diff_focused: bool,
    pub verdicts: &'a [VerdictControl],
}

fn header(props: &ReviewWorkspace<'_>, header: &ReviewHeader, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(|| REVIEW_HEADER_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_3()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(heading(header.heading.clone()).flex_1().min_w_0().truncate())
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(review_actions(REVIEW_VERDICT_PREFIX, props.verdicts, |verdict| {
                            Box::new(action_click(on_action, ReviewAction::OpenSubmit(verdict)))
                        }))
                        .child(compact_button(
                            REVIEW_REFRESH_ID,
                            copy::REVIEW_REFRESH,
                            true,
                            action_click(on_action, ReviewAction::Refresh),
                        ))
                        .child(compact_button(
                            REVIEW_OPEN_PROVIDER_ID,
                            copy::REVIEW_OPEN_PROVIDER,
                            !header.web_url.is_empty(),
                            action_click(on_action, ReviewAction::OpenProvider),
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(badge(header.state, header.state_tone))
                .children(header.draft.then(|| badge(copy::PR_DRAFT, BadgeTone::Neutral)))
                .children(header.from_fork.then(|| badge(copy::REVIEW_FORK, BadgeTone::Neutral)))
                .child(muted_text(SharedString::from(copy::review_author(&header.author))))
                .child(muted_text(SharedString::from(copy::repo_pr_branches(
                    &header.source_branch,
                    &header.target_branch,
                ))))
                .child(muted_text(SharedString::from(header.repository.clone())))
                .child(text_action(
                    REVIEW_COPY_OID_ID,
                    SharedString::from(format!("{} {}", copy::REVIEW_COPY_OID, header.head_short)),
                    true,
                    action_click(on_action, ReviewAction::CopyOid),
                )),
        )
        .children(header.description.as_ref().map(|description| {
            let label = if props.description_open {
                copy::REVIEW_DESCRIPTION_HIDE
            } else {
                copy::REVIEW_DESCRIPTION_SHOW
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(text_action(
                    REVIEW_DESCRIPTION_ID,
                    label,
                    true,
                    action_click(on_action, ReviewAction::ToggleDescription),
                ))
                .children(
                    props
                        .description_open
                        .then(|| div().text_sm().child(SharedString::from(description.clone()))),
                )
        }))
}

fn tree_row(row: &ReviewRow, props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> AnyElement {
    let height = px(theme::REF_ROW_HEIGHT_PX);
    let content = match row {
        ReviewRow::File { index, depth, label, entry } => changed_file_row(
            review_file_id(*index),
            label.clone(),
            *depth,
            entry,
            props.selected == Some(*index),
            action_click(on_action, ReviewAction::SelectFile(*index)),
        )
        .into_any_element(),
        ReviewRow::Directory { path, label, depth, files, collapsed } => directory_row(
            review_directory_id(path),
            label.clone(),
            *depth,
            *files,
            *collapsed,
            action_click(on_action, ReviewAction::ToggleDirectory(path.clone())),
        )
        .into_any_element(),
    };
    div().h(height).flex_none().child(content).into_any_element()
}

fn tree(props: &ReviewWorkspace<'_>, on_action: &ReviewHandler) -> Div {
    div()
        .debug_selector(|| REVIEW_TREE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::REVIEW_TREE_WIDTH_PX))
        .min_h_0()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(theme::PANEL_PADDING_X_PX))
                .py_1()
                .child(muted_text(copy::REVIEW_TAB_FILES))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(text_action(
                            REVIEW_PREVIOUS_FILE_ID,
                            copy::REVIEW_PREVIOUS_FILE,
                            props.selected.is_some_and(|index| index > 0),
                            action_click(on_action, ReviewAction::PreviousFile),
                        ))
                        .child(text_action(
                            REVIEW_NEXT_FILE_ID,
                            copy::REVIEW_NEXT_FILE,
                            props.selected.is_some_and(|index| index + 1 < props.file_count),
                            action_click(on_action, ReviewAction::NextFile),
                        )),
                ),
        )
        .children(
            props
                .truncated
                .then(|| muted_text(copy::FILE_LIST_TRUNCATED).px(px(theme::PANEL_PADDING_X_PX))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .children(props.rows.iter().map(|row| tree_row(row, props, on_action))),
        )
}

fn files_tab(props: &ReviewWorkspace<'_>, diff: Div, on_action: &ReviewHandler) -> Div {
    if props.file_count == 0 {
        return div().flex_1().children(props.files_empty.then(|| {
            empty_state(copy::REVIEW_FILES_EMPTY, None, REVIEW_FILES_EMPTY_SELECTOR).p_3()
        }));
    }
    let body = match (props.selected, props.notice) {
        (None, _) => div()
            .flex_1()
            .child(empty_state(copy::REVIEW_SELECT_FILE, None, REVIEW_SELECT_FILE_SELECTOR).p_3()),
        (Some(_), Some(line)) => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(empty_state(line, None, REVIEW_NOTICE_SELECTOR).p_3())
            .child(diff),
        (Some(_), None) => diff,
    };
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .children((!props.diff_focused).then(|| tree(props, on_action)))
        .child(body)
}

fn frame(props: &ReviewWorkspace<'_>) -> Div {
    div()
        .debug_selector(|| REVIEW_FRAME_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(heading(props.title.clone()).min_w_0())
        .children(
            props.state.map(|pill| {
                div().flex().items_center().child(badge(pill.label.clone(), pill.tone))
            }),
        )
}

fn skeleton_column(lines: usize) -> Div {
    (0..lines).fold(div().flex().flex_col().gap_2().p_3(), |column, index| {
        column.child(skeleton_line(
            theme::REVIEW_SKELETON_WIDTHS[index % theme::REVIEW_SKELETON_WIDTHS.len()],
        ))
    })
}

fn pending_skeleton(selector: &'static str) -> Div {
    div()
        .debug_selector(|| selector.to_owned())
        .flex()
        .flex_1()
        .min_h_0()
        .child(
            skeleton_column(theme::REVIEW_SKELETON_FILES)
                .flex_none()
                .w(px(theme::REVIEW_TREE_WIDTH_PX))
                .border_r_1()
                .border_color(rgb(theme::palette().border)),
        )
        .child(skeleton_column(theme::REVIEW_SKELETON_DIFF_LINES).flex_1())
}

fn pending_body(availability: ReviewAvailability) -> Div {
    match availability {
        ReviewAvailability::Unavailable => {
            div().flex().flex_col().flex_1().min_h_0().p_3().child(empty_state(
                copy::REVIEW_UNAVAILABLE,
                None,
                REVIEW_UNAVAILABLE_SELECTOR,
            ))
        }
        ReviewAvailability::Loading | ReviewAvailability::Ready => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(div().px_3().pt_2().child(progress_bar_indeterminate()))
            .child(pending_skeleton(REVIEW_LOADING_SELECTOR)),
    }
}

pub fn review_workspace(props: &ReviewWorkspace<'_>, diff: Div, on_action: &ReviewHandler) -> Div {
    let root = div()
        .debug_selector(|| REVIEW_ROOT_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(div().px(px(theme::PANEL_PADDING_X_PX)).py_1().child(back_action(
            REVIEW_BACK_ID,
            copy::REVIEW_BACK,
            true,
            action_click(on_action, ReviewAction::Back),
        )));
    match props.header {
        Some(shown) => {
            root.child(header(props, shown, on_action)).child(files_tab(props, diff, on_action))
        }
        None => root.child(frame(props)).child(pending_body(props.availability)),
    }
}
