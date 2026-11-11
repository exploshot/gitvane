use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, Stateful, div, px};

use crate::atoms::ClickHandler;
use crate::atoms::{muted_text, scrolled_rows, virtual_list};
use crate::copy;
use crate::element_ids::{
    GRAPH_EMPTY_SELECTOR, GRAPH_LIST_ID, GRAPH_LIST_SELECTOR, GRAPH_MENU_ID, GRAPH_MENU_SELECTOR,
    GRAPH_NO_MATCHES_SELECTOR, GRAPH_STATUS_SELECTOR,
};
use crate::model::{
    CommitRowView, CommitSelection, GraphColumns, GraphHover, GraphModel, GraphRefView,
    SelectionGesture,
};
use crate::molecules::{
    ColumnDragStart, CommitRowHandlers, CommitRowState, ContextRequest, commit_row, empty_state,
    graph_column_header, ref_menu_row, searched_empty_state, uncommitted_row,
};
use crate::theme;

pub type CommitAction = Rc<dyn Fn(&str, &mut App)>;
pub type RefHover = Rc<dyn Fn(&str, bool, &mut App)>;
pub type CommitFocus = Rc<dyn Fn(&str, bool, &mut App)>;
pub type RefAct = Rc<dyn Fn(&GraphRefView, &mut App)>;
pub type CommitSelect = Rc<dyn Fn(&str, &[String], SelectionGesture, &mut App)>;
pub type UncommittedSelect = Rc<dyn Fn(&mut App)>;

pub struct CommitGraph<'a> {
    pub model: &'a GraphModel,
    pub query: &'a str,
    pub scroll: &'a ScrollHandle,
    pub selected: Option<&'a str>,
    pub members: &'a CommitSelection,
    pub columns: &'a GraphColumns,
    pub now: i64,
    pub menu: Option<&'a str>,
    pub hover: Option<&'a GraphHover>,
    pub uncommitted: usize,
    pub uncommitted_selected: bool,
}

fn ref_menu(row: &CommitRowView, on_hover: &RefHover, on_act: &RefAct) -> AnyElement {
    let sha = row.sha.clone();
    let hover = Rc::clone(on_hover);
    let rows = row.refs.iter().map(|entry| {
        let act = Rc::clone(on_act);
        let target = entry.clone();
        let handler: ClickHandler = Box::new(move |_, _, cx| act(&target, cx));
        ref_menu_row(entry, handler)
    });
    div()
        .id(GRAPH_MENU_ID)
        .debug_selector(|| GRAPH_MENU_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .on_hover(move |hovered, _, cx| hover(&sha, *hovered, cx))
        .children(rows)
        .into_any_element()
}

fn list(
    props: &CommitGraph,
    on_select: &CommitSelect,
    on_menu: &CommitAction,
    on_context: &ContextRequest,
    on_hover: &RefHover,
    on_act: &RefAct,
    on_focus: &CommitFocus,
) -> Stateful<Div> {
    let total = props.model.match_count(props.query);
    let window = scrolled_rows(props.scroll, total, theme::COMMIT_ROW_HEIGHT_PX);
    let rows = props
        .model
        .visible(window.clone(), props.query)
        .into_iter()
        .map(|(view, rail)| {
            let menu =
                (props.menu == Some(view.sha.as_str())).then(|| ref_menu(&view, on_hover, on_act));
            let select = Rc::clone(on_select);
            let overflow = Rc::clone(on_menu);
            let request = Rc::clone(on_context);
            let hover = Rc::clone(on_hover);
            let focus = Rc::clone(on_focus);
            let (select_sha, overflow_sha, context_sha, hover_sha, focus_sha) = (
                view.sha.clone(),
                view.sha.clone(),
                view.sha.clone(),
                view.sha.clone(),
                view.sha.clone(),
            );
            let select_parents = view.parents.clone();
            commit_row(
                &view,
                rail,
                CommitRowState {
                    hover: props.hover,
                    selected: props.selected == Some(view.sha.as_str()),
                    member: props.members.contains(&view.sha),
                    now: props.now,
                },
                props.columns,
                menu,
                CommitRowHandlers {
                    select: Box::new(move |event, _, cx| {
                        let modifiers = event.modifiers();
                        let gesture = SelectionGesture::of(
                            modifiers.shift,
                            modifiers.control || modifiers.platform,
                        );
                        select(&select_sha, &select_parents, gesture, cx)
                    }),
                    overflow: Box::new(move |_, _, cx| overflow(&overflow_sha, cx)),
                    hover: Box::new(move |hovered, _, cx| hover(&hover_sha, *hovered, cx)),
                    focus: Box::new(move |hovered, _, cx| focus(&focus_sha, *hovered, cx)),
                    context: Box::new(move |event, _, cx| {
                        request(&context_sha, event.position, cx)
                    }),
                },
            )
            .into_any_element()
        })
        .collect();
    virtual_list(GRAPH_LIST_ID, props.scroll, total, window, theme::COMMIT_ROW_HEIGHT_PX, rows)
        .debug_selector(|| GRAPH_LIST_SELECTOR.to_owned())
}

pub fn commit_graph(
    props: &CommitGraph,
    on_select: &CommitSelect,
    on_menu: &CommitAction,
    on_uncommitted: &UncommittedSelect,
    on_column: &ColumnDragStart,
    on_context: &ContextRequest,
    on_hover: &RefHover,
    on_act: &RefAct,
    on_focus: &CommitFocus,
) -> Div {
    let open = Rc::clone(on_uncommitted);
    let working = (props.uncommitted > 0).then(|| {
        uncommitted_row(
            props.uncommitted,
            props.uncommitted_selected,
            Box::new(move |_, _, cx| open(cx)),
        )
    });
    let body = if props.model.is_filtered_out(props.query) {
        searched_empty_state(copy::HISTORY_NO_MATCHES, GRAPH_NO_MATCHES_SELECTOR).into_any_element()
    } else if props.model.is_empty() {
        empty_state(props.model.status().line(), None, GRAPH_EMPTY_SELECTOR)
            .p_3()
            .into_any_element()
    } else {
        list(props, on_select, on_menu, on_context, on_hover, on_act, on_focus).into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(graph_column_header(props.columns, on_column))
        .children(working)
        .child(body)
        .child(
            div()
                .debug_selector(|| GRAPH_STATUS_SELECTOR.to_owned())
                .px(px(theme::PANEL_PADDING_X_PX))
                .py_1()
                .child(muted_text(props.model.status_line(props.query))),
        )
}
