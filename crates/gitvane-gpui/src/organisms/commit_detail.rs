use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, div, px, rgb};

use crate::atoms::{ClickHandler, muted_text, panel, scrolled_rows, text_action, virtual_list};
use crate::copy;
use crate::element_ids::{
    DETAIL_BACK_ID, DETAIL_BLAME_ID, DETAIL_EMPTY_SELECTOR, DETAIL_HISTORY_ID, DETAIL_LIST_ID,
    DETAIL_LIST_SELECTOR, INSPECTION_LIST_ID, INSPECTION_LIST_SELECTOR, detail_file_id,
    detail_file_selector, inspection_row_selector,
};
use crate::model::{
    Before, DetailModel, DetailStatus, InspectionMode, InspectionModel, InspectionStatus,
};
use crate::molecules::{
    InspectionRowHandlers, changed_file_row, commit_header, empty_state, inspection_row,
    panel_header,
};
use crate::theme;

pub type FileAction = Rc<dyn Fn(usize, &mut App)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailIntent {
    Inspect(InspectionMode),
    Close,
    Navigate(String),
    Before(Before),
}

pub type IntentAction = Rc<dyn Fn(DetailIntent, &mut App)>;

pub struct DetailActions {
    pub on_file: FileAction,
    pub on_intent: IntentAction,
}

pub struct CommitDetail<'a> {
    pub model: &'a DetailModel,
    pub scroll: &'a ScrollHandle,
    pub inspection_scroll: &'a ScrollHandle,
}

fn intent_handler(on_intent: &IntentAction, intent: DetailIntent) -> ClickHandler {
    let action = Rc::clone(on_intent);
    Box::new(move |_, _, cx| action(intent.clone(), cx))
}

fn notice(line: &'static str, detail: Option<&'static str>) -> AnyElement {
    empty_state(line, detail, DETAIL_EMPTY_SELECTOR).p_3().into_any_element()
}

fn file_list(props: &CommitDetail, on_file: &FileAction) -> AnyElement {
    let model = props.model;
    if model.is_empty() {
        return notice(copy::DETAIL_NO_FILES, None);
    }
    let total = model.len();
    let window = scrolled_rows(props.scroll, total);
    let rows = model
        .visible(window.clone())
        .iter()
        .enumerate()
        .map(|(offset, file)| {
            let index = window.start + offset;
            let action = Rc::clone(on_file);
            div()
                .debug_selector(move || detail_file_selector(index))
                .size_full()
                .child(changed_file_row(
                    detail_file_id(index),
                    file,
                    model.selected() == Some(index),
                    move |_, _, cx| action(index, cx),
                ))
                .into_any_element()
        })
        .collect();
    virtual_list(DETAIL_LIST_ID, props.scroll, total, window, rows)
        .debug_selector(|| DETAIL_LIST_SELECTOR.to_owned())
        .into_any_element()
}

fn inspection_list(
    inspection: &InspectionModel,
    scroll: &ScrollHandle,
    on_intent: &IntentAction,
) -> AnyElement {
    match inspection.status() {
        InspectionStatus::Closed | InspectionStatus::Loading => {
            notice(copy::INSPECTION_LOADING, None)
        }
        InspectionStatus::Failed => notice(copy::INSPECTION_FAILED, None),
        InspectionStatus::Unavailable(reason) => notice(reason.line(), Some(reason.detail())),
        InspectionStatus::Ready if inspection.is_empty() => notice(
            inspection.mode().map_or(copy::INSPECTION_NO_LINES, InspectionMode::empty_line),
            None,
        ),
        InspectionStatus::Ready => {
            let total = inspection.len();
            let window = scrolled_rows(scroll, total);
            let rows = inspection
                .visible(window.clone())
                .iter()
                .enumerate()
                .map(|(offset, row)| {
                    let index = window.start + offset;
                    let handlers = InspectionRowHandlers {
                        navigate: intent_handler(
                            on_intent,
                            DetailIntent::Navigate(row.sha.clone()),
                        ),
                        before: row
                            .before
                            .clone()
                            .map(|before| intent_handler(on_intent, DetailIntent::Before(before))),
                    };
                    div()
                        .debug_selector(move || inspection_row_selector(index))
                        .size_full()
                        .child(inspection_row(index, row, handlers))
                        .into_any_element()
                })
                .collect();
            virtual_list(INSPECTION_LIST_ID, scroll, total, window, rows)
                .debug_selector(|| INSPECTION_LIST_SELECTOR.to_owned())
                .into_any_element()
        }
    }
}

fn files_header(props: &CommitDetail, on_intent: &IntentAction) -> Div {
    let model = props.model;
    let inspection = model.inspection();
    let header = div()
        .flex()
        .items_center()
        .gap_3()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .border_b_1()
        .border_color(rgb(theme::palette().border));
    if let Some(mode) = inspection.mode() {
        return header
            .child(text_action(
                DETAIL_BACK_ID,
                copy::DETAIL_BACK,
                true,
                intent_handler(on_intent, DetailIntent::Close),
            ))
            .child(muted_text(SharedString::from(copy::inspection_title(
                mode.label(),
                inspection.path(),
            ))));
    }
    let selected = model.selected().is_some();
    header
        .child(muted_text(SharedString::from(copy::detail_files(model.len()))))
        .children(model.truncation().map(|truncation| {
            muted_text(SharedString::from(copy::stats_truncated(
                truncation.shown,
                truncation.total,
            )))
        }))
        .child(text_action(
            DETAIL_HISTORY_ID,
            copy::DETAIL_HISTORY,
            selected,
            intent_handler(on_intent, DetailIntent::Inspect(InspectionMode::History)),
        ))
        .child(text_action(
            DETAIL_BLAME_ID,
            copy::DETAIL_BLAME,
            selected,
            intent_handler(on_intent, DetailIntent::Inspect(InspectionMode::Blame)),
        ))
}

fn files(props: &CommitDetail, actions: &DetailActions) -> Div {
    let list = if props.model.inspection().mode().is_some() {
        inspection_list(props.model.inspection(), props.inspection_scroll, &actions.on_intent)
    } else {
        file_list(props, &actions.on_file)
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(files_header(props, &actions.on_intent))
        .child(list)
}

pub fn commit_detail(props: &CommitDetail, actions: &DetailActions) -> Div {
    let body = match props.model.status() {
        DetailStatus::Idle => notice(copy::DETAIL_IDLE, None),
        DetailStatus::Loading => notice(copy::DETAIL_LOADING, None),
        DetailStatus::Failed => notice(copy::DETAIL_LOAD_FAILED, None),
        DetailStatus::Unavailable(reason) => notice(reason.line(), Some(reason.detail())),
        DetailStatus::Ready => div()
            .flex()
            .flex_1()
            .min_h_0()
            .children(props.model.header().map(commit_header))
            .child(files(props, actions))
            .into_any_element(),
    };
    panel()
        .flex_1()
        .h(px(theme::DETAIL_HEIGHT_PX))
        .child(panel_header(copy::DETAIL_TITLE))
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}
