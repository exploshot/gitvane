use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, action_click, back_action, badge, compact_button, heading,
    muted_text, text_action,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_BACK_ID, REVIEW_COPY_OID_ID, REVIEW_DESCRIPTION_ID, REVIEW_FAILED_SELECTOR,
    REVIEW_FILES_EMPTY_SELECTOR, REVIEW_HEADER_SELECTOR, REVIEW_LOADING_SELECTOR,
    REVIEW_NEXT_FILE_ID, REVIEW_NOTICE_SELECTOR, REVIEW_OPEN_PROVIDER_ID, REVIEW_PREVIOUS_FILE_ID,
    REVIEW_REFRESH_ID, REVIEW_ROOT_SELECTOR, REVIEW_SELECT_FILE_SELECTOR, REVIEW_TREE_SELECTOR,
    review_directory_id, review_file_id,
};
use crate::model::{DetailRow, FileEntry, ReviewHeader, ReviewPhase};
use crate::molecules::{changed_file_row, directory_row, empty_state};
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
}

pub type ReviewHandler = ActionHandler<ReviewAction>;

pub struct ReviewWorkspace<'a> {
    pub phase: &'a ReviewPhase,
    pub header: Option<&'a ReviewHeader>,
    pub description_open: bool,
    pub rows: &'a [DetailRow],
    pub entries: &'a [FileEntry],
    pub selected: Option<usize>,
    pub truncated: bool,
    pub notice: Option<&'static str>,
    pub diff_focused: bool,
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
                .children(header.draft.then(|| badge(copy::REVIEW_DRAFT, BadgeTone::Neutral)))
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

fn tree_row(
    row: &DetailRow,
    props: &ReviewWorkspace<'_>,
    on_action: &ReviewHandler,
) -> Option<AnyElement> {
    let height = px(theme::REF_ROW_HEIGHT_PX);
    match row {
        DetailRow::File { index, depth, label } => {
            let file = props.entries.get(*index)?;
            Some(
                div()
                    .h(height)
                    .flex_none()
                    .child(changed_file_row(
                        review_file_id(*index),
                        label.clone(),
                        *depth,
                        file,
                        props.selected == Some(*index),
                        action_click(on_action, ReviewAction::SelectFile(*index)),
                    ))
                    .into_any_element(),
            )
        }
        DetailRow::Directory { path, label, depth, files, collapsed } => Some(
            div()
                .h(height)
                .flex_none()
                .child(directory_row(
                    review_directory_id(path),
                    label.clone(),
                    *depth,
                    *files,
                    *collapsed,
                    action_click(on_action, ReviewAction::ToggleDirectory(path.clone())),
                ))
                .into_any_element(),
        ),
    }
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
                            props.selected.is_some_and(|index| index + 1 < props.entries.len()),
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
                .children(props.rows.iter().filter_map(|row| tree_row(row, props, on_action))),
        )
}

fn files_tab(props: &ReviewWorkspace<'_>, diff: Div, on_action: &ReviewHandler) -> Div {
    if props.entries.is_empty() {
        return div()
            .flex_1()
            .child(empty_state(copy::REVIEW_FILES_EMPTY, None, REVIEW_FILES_EMPTY_SELECTOR).p_3());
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
    match props.phase {
        ReviewPhase::Loading => {
            root.child(empty_state(copy::REVIEW_LOADING, None, REVIEW_LOADING_SELECTOR).p_3())
        }
        ReviewPhase::Failed => root
            .child(empty_state(copy::REVIEW_LOAD_FAILED_LINE, None, REVIEW_FAILED_SELECTOR).p_3()),
        ReviewPhase::Ready => root
            .children(props.header.map(|shown| header(props, shown, on_action)))
            .child(files_tab(props, diff, on_action)),
    }
}
