use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FontWeight, MouseButton, MouseDownEvent, ScrollHandle, SharedString,
    Stateful, div, px, rgb,
};

use crate::atoms::{
    ClickHandler, IconName, SurfaceVariant, icon, muted_text, scrolled_rows, surface, text_action,
    virtual_list,
};
use crate::copy;
use crate::element_ids::{
    DETAIL_BACK_ID, DETAIL_BLAME_ID, DETAIL_EMPTY_SELECTOR, DETAIL_FILES_EYEBROW_SELECTOR,
    DETAIL_HISTORY_ID, DETAIL_LIST_ID, DETAIL_LIST_SELECTOR, DETAIL_MISSING_SHA_SELECTOR,
    DETAIL_SUMMARY_SELECTOR, DETAIL_TOOLBAR_SELECTOR, DETAIL_VIEW_TOGGLE_ID, INSPECTION_LIST_ID,
    INSPECTION_LIST_SELECTOR, INSPECTOR_SELECTOR, INSPECTOR_TOGGLE_ID, detail_directory_id,
    detail_directory_selector, detail_file_id, detail_file_selector, inspection_row_selector,
};
use crate::model::{
    Before, DetailModel, DetailRow, DetailStatus, InspectionMode, InspectionModel,
    InspectionStatus, Preview, SplitLayout, Unavailable,
};
use crate::molecules::{
    CommitHeaderProps, HashAction, InspectionRowHandlers, IssueHover, IssueOpen, RowContext,
    changed_file_row, commit_header, directory_row, empty_state, inspection_row, panel_header,
    stat_summary, untitled_panel_header,
};
use crate::organisms::diff_viewer::{DiffViewer, LayoutAction, diff_viewer};
use crate::theme;

pub type FileAction = Rc<dyn Fn(usize, &mut App)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailIntent {
    Inspect(InspectionMode),
    Close,
    Navigate(String),
    CopyHash(String),
    Before(Before),
    Preview(Preview),
    ToggleTree,
    ToggleDirectory(String),
    ToggleInspector,
}

pub type IntentAction = Rc<dyn Fn(DetailIntent, &mut App)>;

pub struct DetailActions {
    pub on_file: FileAction,
    pub on_file_context: RowContext,
    pub on_intent: IntentAction,
    pub on_issue: IssueOpen,
    pub on_issue_hover: IssueHover,
}

pub struct CommitDetail<'a> {
    pub model: &'a DetailModel,
    pub scroll: &'a ScrollHandle,
    pub inspection_scroll: &'a ScrollHandle,
    pub layout: &'a SplitLayout,
    pub issue_binding: ReferenceBinding<'a>,
    pub preview: Option<PreviewDiff<'a>>,
}

pub struct PreviewDiff<'a> {
    pub viewer: DiffViewer<'a>,
    pub on_layout: &'a LayoutAction,
}

fn intent_handler(on_intent: &IntentAction, intent: DetailIntent) -> ClickHandler {
    let action = Rc::clone(on_intent);
    Box::new(move |_, _, cx| action(intent.clone(), cx))
}

fn hash_action(on_intent: &IntentAction, intent: fn(String) -> DetailIntent) -> HashAction {
    let action = Rc::clone(on_intent);
    Rc::new(move |sha, cx| action(intent(sha.to_owned()), cx))
}

fn clock_notice(line: &'static str, detail: Option<&'static str>, sha: Option<&str>) -> AnyElement {
    let palette = theme::palette();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .p_3()
                .child(
                    icon(IconName::Clock, palette.text_muted).size(px(theme::EMPTY_ICON_SIZE_PX)),
                )
                .child(empty_state(line, detail, DETAIL_EMPTY_SELECTOR)),
        )
        .children(sha.map(|sha| {
            div()
                .debug_selector(|| DETAIL_MISSING_SHA_SELECTOR.to_owned())
                .px(px(theme::DETAIL_PADDING_PX))
                .pb(px(theme::DETAIL_SECTION_GAP_PX))
                .font_family(theme::MONO_FONT_FAMILY)
                .text_size(px(theme::DETAIL_HASH_TEXT_PX))
                .text_color(rgb(palette.text_secondary))
                .child(SharedString::from(sha.to_owned()))
        }))
        .into_any_element()
}

fn notice(line: &'static str, detail: Option<&'static str>) -> AnyElement {
    empty_state(line, detail, DETAIL_EMPTY_SELECTOR).p_3().into_any_element()
}

fn pending_body() -> AnyElement {
    div().flex_1().debug_selector(|| DETAIL_EMPTY_SELECTOR.to_owned()).into_any_element()
}

fn detail_row(
    model: &DetailModel,
    position: usize,
    row: DetailRow,
    actions: &DetailActions,
) -> AnyElement {
    match row {
        DetailRow::File { index, depth, label } => {
            let action = Rc::clone(&actions.on_file);
            let context = Rc::clone(&actions.on_file_context);
            div()
                .debug_selector(move || detail_file_selector(index))
                .size_full()
                .children(model.file(index).map(|file| {
                    changed_file_row(
                        detail_file_id(index),
                        label,
                        depth,
                        file,
                        model.selected() == Some(index),
                        None,
                        move |_, _, cx| action(index, cx),
                    )
                    .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                        context(index, event.position, cx)
                    })
                }))
                .into_any_element()
        }
        DetailRow::Directory { path, label, depth, files, collapsed } => {
            let handler = intent_handler(&actions.on_intent, DetailIntent::ToggleDirectory(path));
            div()
                .debug_selector(move || detail_directory_selector(position))
                .size_full()
                .child(directory_row(
                    detail_directory_id(position),
                    label,
                    depth,
                    files,
                    None,
                    collapsed,
                    handler,
                ))
                .into_any_element()
        }
    }
}

fn file_list(props: &CommitDetail, actions: &DetailActions) -> AnyElement {
    let model = props.model;
    if model.is_empty() {
        return notice(copy::DETAIL_NO_FILES, None);
    }
    let total = model.row_count();
    let window = scrolled_rows(props.scroll, total, theme::COMMIT_ROW_HEIGHT_PX);
    let rows = model
        .visible_rows(window.clone())
        .into_iter()
        .enumerate()
        .map(|(offset, row)| detail_row(model, window.start + offset, row, actions))
        .collect();
    virtual_list(DETAIL_LIST_ID, props.scroll, total, window, theme::COMMIT_ROW_HEIGHT_PX, rows)
        .debug_selector(|| DETAIL_LIST_SELECTOR.to_owned())
        .into_any_element()
}

fn inspection_list(
    inspection: &InspectionModel,
    scroll: &ScrollHandle,
    on_intent: &IntentAction,
) -> AnyElement {
    match inspection.status() {
        InspectionStatus::Closed | InspectionStatus::Loading | InspectionStatus::Failed => {
            pending_body()
        }
        InspectionStatus::Unavailable(reason) => notice(reason.line(), Some(reason.detail())),
        InspectionStatus::Ready if inspection.is_empty() => notice(
            inspection.mode().map_or(copy::INSPECTION_NO_LINES, InspectionMode::empty_line),
            None,
        ),
        InspectionStatus::Ready => {
            let total = inspection.len();
            let window = scrolled_rows(scroll, total, theme::COMMIT_ROW_HEIGHT_PX);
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
                        preview: row.preview.clone().map(|preview| {
                            intent_handler(on_intent, DetailIntent::Preview(preview))
                        }),
                    };
                    div()
                        .debug_selector(move || inspection_row_selector(index))
                        .size_full()
                        .child(inspection_row(index, row, handlers))
                        .into_any_element()
                })
                .collect();
            virtual_list(
                INSPECTION_LIST_ID,
                scroll,
                total,
                window,
                theme::COMMIT_ROW_HEIGHT_PX,
                rows,
            )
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
    let eyebrow = div()
        .debug_selector(|| DETAIL_FILES_EYEBROW_SELECTOR.to_owned())
        .px(px(theme::PANEL_PADDING_X_PX))
        .pt(px(theme::FILES_EYEBROW_PADDING_TOP_PX))
        .text_size(px(theme::FILES_EYEBROW_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::palette().text_muted))
        .child(copy::DETAIL_FILES_EYEBROW);
    let selected = model.selected().is_some();
    let toolbar = div()
        .debug_selector(|| DETAIL_TOOLBAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap(px(theme::FILES_TOOLBAR_GAP_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .py(px(theme::FILES_TOOLBAR_PADDING_Y_PX))
        .child(text_action(
            DETAIL_VIEW_TOGGLE_ID,
            if model.is_tree() { copy::DETAIL_VIEW_LIST } else { copy::DETAIL_VIEW_TREE },
            !model.is_empty(),
            intent_handler(on_intent, DetailIntent::ToggleTree),
        ))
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
        .children(model.truncation().map(|truncation| {
            muted_text(SharedString::from(copy::stats_truncated(
                truncation.shown,
                truncation.total,
            )))
        }));
    div()
        .flex()
        .flex_col()
        .child(eyebrow)
        .children((!model.is_empty()).then(|| {
            stat_summary(model.len(), model.totals())
                .debug_selector(|| DETAIL_SUMMARY_SELECTOR.to_owned())
        }))
        .child(toolbar)
}

fn files(props: &CommitDetail, actions: &DetailActions) -> Div {
    let list = if props.model.inspection().mode().is_some() {
        inspection_list(props.model.inspection(), props.inspection_scroll, &actions.on_intent)
    } else {
        file_list(props, actions)
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(files_header(props, &actions.on_intent))
        .child(list)
        .children(props.preview.as_ref().map(|preview| {
            div()
                .flex()
                .flex_none()
                .h(px(theme::INSPECTION_PREVIEW_HEIGHT_PX))
                .child(diff_viewer(&preview.viewer, preview.on_layout))
        }))
}

pub fn commit_detail(props: &CommitDetail, actions: &DetailActions) -> Div {
    let body = match props.model.status() {
        DetailStatus::Idle => clock_notice(copy::DETAIL_IDLE, None, None),
        DetailStatus::Loading | DetailStatus::Failed => pending_body(),
        DetailStatus::Unavailable(Unavailable::Commit) => clock_notice(
            Unavailable::Commit.line(),
            Some(copy::DETAIL_SELECTED_GUIDANCE),
            props.model.missing_sha(),
        ),
        DetailStatus::Unavailable(reason) => notice(reason.line(), Some(reason.detail())),
        DetailStatus::Ready => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(props.model.header().map(|header| {
                commit_header(&CommitHeaderProps {
                    header,
                    copied: props.model.copied(),
                    on_reveal: &hash_action(&actions.on_intent, DetailIntent::Navigate),
                    on_copy: &hash_action(&actions.on_intent, DetailIntent::CopyHash),
                    issue_binding: props.issue_binding,
                    on_issue: &actions.on_issue,
                    on_issue_hover: &actions.on_issue_hover,
                })
            }))
            .child(files(props, actions))
            .into_any_element(),
    };
    inspector_panel(props.layout, copy::DETAIL_TITLE, &actions.on_intent, body)
}

pub fn inspector_panel(
    layout: &SplitLayout,
    title: &'static str,
    on_intent: &IntentAction,
    body: AnyElement,
) -> Div {
    let toggle = text_action(
        INSPECTOR_TOGGLE_ID,
        if layout.is_collapsed() { copy::INSPECTOR_EXPAND } else { copy::INSPECTOR_COLLAPSE },
        true,
        intent_handler(on_intent, DetailIntent::ToggleInspector),
    );
    side_panel(layout, title, toggle, body).debug_selector(|| INSPECTOR_SELECTOR.to_owned())
}

pub fn side_panel(
    layout: &SplitLayout,
    title: impl Into<SharedString>,
    toggle: Stateful<Div>,
    body: AnyElement,
) -> Div {
    let panel = surface(SurfaceVariant::Island).flex_none().h_full().w(px(layout.rendered_width()));
    if layout.is_collapsed() {
        return panel.child(untitled_panel_header().child(toggle));
    }
    panel
        .child(panel_header(title).child(toggle))
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}
