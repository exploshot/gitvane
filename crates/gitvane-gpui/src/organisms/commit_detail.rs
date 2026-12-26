use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, MouseButton, MouseDownEvent, ScrollHandle,
    SharedString, Stateful, div, px, rgb,
};
use shared_types::agent_runtime::AgentRunId;

use crate::atoms::{
    ClickHandler, IconName, RunOpen, SurfaceVariant, flow_leading_px, flow_rows, flow_window_after,
    icon, muted_text, press, press_if, scrollbar_frame, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    DETAIL_EMPTY_SELECTOR, DETAIL_FILES_EYEBROW_SELECTOR, DETAIL_LIST_ID, DETAIL_LIST_SELECTOR,
    DETAIL_MISSING_SHA_SELECTOR, DETAIL_SCROLL_ID, DETAIL_SUMMARY_SELECTOR,
    DETAIL_TOOLBAR_SELECTOR, DETAIL_VIEW_TOGGLE_ID, INSPECTOR_SELECTOR, INSPECTOR_TOGGLE_ID,
    SCROLL_FRAME_SUFFIX, detail_directory_id, detail_directory_selector, detail_file_id,
    detail_file_selector,
};
use crate::model::{
    AgentMarkView, DetailModel, DetailRow, DetailStatus, RowHeights, SplitLayout, Unavailable,
};
use crate::molecules::{
    CommitHeaderProps, HashAction, IssueHover, IssueOpen, RowContext, changed_file_row,
    commit_header, directory_row, empty_state, panel_header, stat_summary, untitled_panel_header,
};
use crate::theme;
use gpui_base::v_flex;

pub type FileAction = Rc<dyn Fn(usize, &mut App)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailIntent {
    Navigate(String),
    CopyHash(String),
    Explain(String),
    ExplainFile { sha: String, path: String },
    ToggleTree,
    ToggleDirectory(String),
    ToggleInspector,
    OpenAgentRun(AgentRunId),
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
    pub layout: &'a SplitLayout,
    pub issue_binding: ReferenceBinding<'a>,
    pub now: i64,
    pub agent_mark: Option<&'a AgentMarkView>,
}

fn intent_handler(on_intent: &IntentAction, intent: DetailIntent) -> ClickHandler {
    let action = Rc::clone(on_intent);
    Box::new(move |_, _, cx| action(intent.clone(), cx))
}

fn hash_action(on_intent: &IntentAction, intent: fn(String) -> DetailIntent) -> HashAction {
    let action = Rc::clone(on_intent);
    Rc::new(move |sha, cx| action(intent(sha.to_owned()), cx))
}

fn run_action(on_intent: &IntentAction) -> RunOpen {
    let action = Rc::clone(on_intent);
    Rc::new(move |run, cx| action(DetailIntent::OpenAgentRun(run), cx))
}

fn clock_notice(line: &'static str, detail: Option<&'static str>, sha: Option<&str>) -> AnyElement {
    let palette = theme::palette();
    v_flex()
        .child(
            v_flex()
                .items_center()
                .p_3()
                .child(icon(IconName::Clock, palette.text_muted).size(px(theme::ICON_EMPTY_PX)))
                .child(empty_state(line, detail, DETAIL_EMPTY_SELECTOR)),
        )
        .children(sha.map(|sha| {
            div()
                .debug_selector(|| DETAIL_MISSING_SHA_SELECTOR.to_owned())
                .px(px(theme::SPACE_16_PX))
                .pb(px(theme::SPACE_12_PX))
                .font_family(theme::MONO_FONT_FAMILY)
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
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
                    .when(model.selected() == Some(index), |row| row.aria_active_descendant())
                }))
                .into_any_element()
        }
        DetailRow::Directory { path, label, depth, files, collapsed, .. } => {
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
    let heights = RowHeights::uniform(total, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
    let leading = flow_leading_px(props.scroll, theme::DETAIL_LIST_CHILD_INDEX);
    let window = flow_window_after(props.scroll, &heights, leading);
    let rows = model
        .visible_rows(window.clone())
        .into_iter()
        .enumerate()
        .map(|(offset, row)| detail_row(model, window.start + offset, row, actions))
        .collect();
    flow_rows(&heights, window, rows)
        .id(DETAIL_LIST_ID)
        .debug_selector(|| DETAIL_LIST_SELECTOR.to_owned())
        .into_any_element()
}

fn files_header(props: &CommitDetail, on_intent: &IntentAction) -> Div {
    let model = props.model;
    let eyebrow = div()
        .debug_selector(|| DETAIL_FILES_EYEBROW_SELECTOR.to_owned())
        .px(px(theme::SPACE_16_PX))
        .pt(px(theme::SPACE_12_PX))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::palette().text_muted))
        .child(copy::DETAIL_FILES_EYEBROW);
    let toolbar = layout::inline(px(theme::SPACE_8_PX))
        .debug_selector(|| DETAIL_TOOLBAR_SELECTOR.to_owned())
        .px(px(theme::SPACE_16_PX))
        .py(px(theme::SPACE_4_PX))
        .child(text_action(
            DETAIL_VIEW_TOGGLE_ID,
            if model.is_tree() { copy::DETAIL_VIEW_LIST } else { copy::DETAIL_VIEW_TREE },
            press_if(!model.is_empty(), intent_handler(on_intent, DetailIntent::ToggleTree)),
        ))
        .children(model.truncation().map(|truncation| {
            muted_text(SharedString::from(copy::stats_truncated(
                truncation.shown,
                truncation.total,
            )))
        }));
    v_flex()
        .child(eyebrow)
        .children((!model.is_empty()).then(|| {
            stat_summary(model.len(), model.totals())
                .debug_selector(|| DETAIL_SUMMARY_SELECTOR.to_owned())
        }))
        .child(toolbar)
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
        DetailStatus::Ready => scrollbar_frame(
            DETAIL_SCROLL_ID,
            props.scroll,
            v_flex()
                .min_w_0()
                .id((ElementId::from(DETAIL_SCROLL_ID), SCROLL_FRAME_SUFFIX))
                .children(props.model.header().map(|header| {
                    commit_header(&CommitHeaderProps {
                        header,
                        now: props.now,
                        copied: props.model.copied(),
                        on_reveal: &hash_action(&actions.on_intent, DetailIntent::Navigate),
                        on_copy: &hash_action(&actions.on_intent, DetailIntent::CopyHash),
                        on_explain: &hash_action(&actions.on_intent, DetailIntent::Explain),
                        issue_binding: props.issue_binding,
                        on_issue: &actions.on_issue,
                        on_issue_hover: &actions.on_issue_hover,
                        agent_mark: props.agent_mark,
                        on_open_run: &run_action(&actions.on_intent),
                    })
                }))
                .child(files_header(props, &actions.on_intent))
                .child(file_list(props, actions)),
        )
        .into_any_element(),
    };
    inspector_panel(props.layout, copy::DETAIL_TITLE, &actions.on_intent, body)
}

pub fn inspector_panel(
    layout: &SplitLayout,
    title: impl Into<SharedString>,
    on_intent: &IntentAction,
    body: AnyElement,
) -> Div {
    let toggle = text_action(
        INSPECTOR_TOGGLE_ID,
        if layout.is_collapsed() { copy::INSPECTOR_EXPAND } else { copy::INSPECTOR_COLLAPSE },
        press(intent_handler(on_intent, DetailIntent::ToggleInspector)),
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
    panel.child(panel_header(title).child(toggle)).child(v_flex().flex_1().min_h_0().child(body))
}
