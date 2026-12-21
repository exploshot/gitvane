use std::collections::VecDeque;
use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Deferred, Div, FocusHandle, Pixels, Point, Role, ScrollHandle, Stateful, div,
    px,
};
use workspace_runtime::graph_rows::RowRail;

use crate::atoms::{ClickHandler, ScrollRegion, scrolled_rows, virtual_list};
use crate::copy;
use crate::element_ids::{
    GRAPH_EMPTY_SELECTOR, GRAPH_LIST_ID, GRAPH_LIST_SELECTOR, GRAPH_MENU_ID, GRAPH_MENU_SELECTOR,
};
use crate::model::{
    BranchCardView, CardView, CommitCardView, CommitRowView, CommitSelection, GraphColumns,
    GraphHeat, GraphHover, GraphModel, GraphRefView, GraphRow, ReorderGate, SelectionGesture,
    WorktreeRowView,
};
use crate::molecules::{
    BranchDropWiring, BranchNameDraft, ColumnGestureHandler, CommitHovercard, CommitRowHandlers,
    CommitRowState, ContextRequest, DismissHandler, HashAction, InsightsToggle, IssueClick,
    IssueHover, IssueOpen, SourcePicker, UncommittedRowHandlers, UncommittedRowState,
    branch_hovercard, branch_name_field, commit_hovercard, commit_row, empty_state,
    graph_column_header, hovercard_host, issue_hovercard, issue_hovercard_loading, keyed_hover,
    ref_menu_row, uncommitted_row,
};
use crate::organisms::graph_insights::{GraphInsightsProps, graph_insights};
use crate::theme;
use gpui_base::v_flex;

pub fn commit_rows_scope(rows: impl IntoElement, focus: &FocusHandle) -> Div {
    div().relative().flex().flex_col().flex_1().min_w_0().min_h_0().track_focus(focus).child(rows)
}

pub type CommitAction = Rc<dyn Fn(&str, &mut App)>;
pub type CardHover = Rc<dyn Fn(&str, bool, Point<Pixels>, &mut App)>;
pub type CommitFocus = Rc<dyn Fn(&str, bool, &mut App)>;
pub type CommitReorder = Rc<dyn Fn(&str, &str, &mut App)>;
pub type RefAct = Rc<dyn Fn(&GraphRefView, &mut App)>;
pub type CommitSelect = Rc<dyn Fn(&str, &[String], SelectionGesture, &mut App)>;
pub type UncommittedSelect = Rc<dyn Fn(&str, &mut App)>;
pub type WorktreeOpen = Rc<dyn Fn(&str, &mut App)>;

pub struct GraphIssueCard<'a> {
    pub body: Option<&'a CardView>,
    pub sources: Option<SourcePicker>,
    pub key: &'a str,
    pub anchor: Point<Pixels>,
}

pub struct CommitGraph<'a> {
    pub model: &'a GraphModel,
    pub found: &'a VecDeque<usize>,
    pub scroll: &'a ScrollHandle,
    pub selected: Option<&'a str>,
    pub members: &'a CommitSelection,
    pub columns: &'a GraphColumns,
    pub now: i64,
    pub menu: Option<&'a str>,
    pub menu_highlight: Option<usize>,
    pub hover: Option<&'a GraphHover>,
    pub card: Option<&'a CommitCardView>,
    pub branch_card: Option<&'a BranchCardView>,
    pub branch_anchor: Point<Pixels>,
    pub card_anchor: Point<Pixels>,
    pub card_pinned: bool,
    pub card_copied: bool,
    pub issue_card: Option<GraphIssueCard<'a>>,
    pub cursor: Option<&'a str>,
    pub uncommitted_selected: Option<&'a str>,
    pub open_pending: bool,
    pub issue_binding: ReferenceBinding<'a>,
    pub insights: Option<GraphInsightsProps<'a>>,
    pub heat: &'a GraphHeat,
    pub reorder: ReorderGate<'a>,
    pub branch_draft: Option<(&'a str, BranchNameDraft<'a>)>,
}

pub struct CommitGraphHandlers<'a> {
    pub on_select: &'a CommitSelect,
    pub on_menu: &'a CommitAction,
    pub on_uncommitted: &'a UncommittedSelect,
    pub on_open_worktree: &'a WorktreeOpen,
    pub on_column: &'a ColumnGestureHandler,
    pub on_context: &'a ContextRequest,
    pub on_card: &'a CardHover,
    pub on_card_dismiss: &'a DismissHandler,
    pub on_branch: &'a CardHover,
    pub on_copy: &'a HashAction,
    pub on_issue: &'a IssueOpen,
    pub on_issue_hover: &'a IssueHover,
    pub on_act: &'a RefAct,
    pub on_focus: &'a CommitFocus,
    pub on_reorder: &'a CommitReorder,
    pub branch_drop: &'a BranchDropWiring,
}

fn ref_menu(
    row: &CommitRowView,
    props: &CommitGraph,
    handlers: &CommitGraphHandlers,
) -> AnyElement {
    let rows = row.refs.iter().enumerate().map(|(index, entry)| {
        let act = Rc::clone(handlers.on_act);
        let target = entry.clone();
        let handler: ClickHandler = Box::new(move |_, _, cx| act(&target, cx));
        ref_menu_row(entry, props.open_pending, props.menu_highlight == Some(index), handler)
    });
    div()
        .debug_selector(|| GRAPH_MENU_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
        .scroll_y_fit(GRAPH_MENU_ID)
        .children(rows)
        .into_any_element()
}

fn card_panel(
    props: &CommitGraph,
    view: &CommitRowView,
    handlers: &CommitGraphHandlers,
) -> Option<Deferred> {
    let card = props.card.filter(|card| {
        card.sha == *view.sha && props.branch_card.is_none() && props.issue_card.is_none()
    })?;
    let dismiss = Rc::clone(handlers.on_card_dismiss);
    let panel = commit_hovercard(CommitHovercard {
        card,
        pinned: props.card_pinned,
        copied: props.card_copied,
        issue_binding: props.issue_binding,
        on_copy: handlers.on_copy,
        on_issue: handlers.on_issue,
        on_issue_hover: handlers.on_issue_hover,
    });
    Some(hovercard_host(
        panel.into_any_element(),
        theme::COMMIT_CARD_WIDTH_PX,
        props.card_anchor,
        keyed_hover(handlers.on_card, &view.sha),
        Some(dismiss),
    ))
}

fn branch_panel(props: &CommitGraph, handlers: &CommitGraphHandlers) -> Option<Deferred> {
    let card = props.branch_card?;
    Some(hovercard_host(
        branch_hovercard(card).into_any_element(),
        theme::BRANCH_CARD_WIDTH_PX,
        props.branch_anchor,
        keyed_hover(handlers.on_branch, &card.entry.id),
        None,
    ))
}

fn commit_item(
    props: &CommitGraph,
    handlers: &CommitGraphHandlers,
    view: Rc<CommitRowView>,
    rail: RowRail,
    hover: Option<&GraphHover>,
) -> AnyElement {
    let menu = (props.menu == Some(view.sha.as_ref())).then(|| ref_menu(&view, props, handlers));
    let select = Rc::clone(handlers.on_select);
    let overflow = Rc::clone(handlers.on_menu);
    let request = Rc::clone(handlers.on_context);
    let focus = Rc::clone(handlers.on_focus);
    let card = card_panel(props, &view, handlers);
    let name_field = props
        .branch_draft
        .as_ref()
        .filter(|(sha, _)| *sha == view.sha.as_ref())
        .map(|(_, draft)| branch_name_field(draft));
    let card_hover = Rc::clone(handlers.on_card);
    let card_move = Rc::clone(handlers.on_card);
    let sha = Rc::clone(&view.sha);
    let (move_sha, select_sha, overflow_sha, context_sha, focus_sha, target_sha) =
        (Rc::clone(&sha), Rc::clone(&sha), Rc::clone(&sha), Rc::clone(&sha), Rc::clone(&sha), sha);
    let select_parents = Rc::clone(&view.parents);
    let reorder = Rc::clone(handlers.on_reorder);
    commit_row(
        &view,
        rail,
        CommitRowState {
            hover,
            selected: props.selected == Some(view.sha.as_ref()),
            member: props.members.contains(&view.sha),
            cursor: props.cursor == Some(view.sha.as_ref()),
            now: props.now,
            issue_binding: props.issue_binding,
            reorder: props.reorder.refusal(&view.sha),
            found: props.model.hit_rank(props.found, &view.sha).is_some(),
            heat: props.model.snapshot().and_then(|snapshot| {
                props.heat.percent(snapshot, (props.model.origin() + view.index) as u64)
            }),
        },
        props.columns,
        menu,
        name_field,
        CommitRowHandlers {
            select: Box::new(move |event, _, cx| {
                let modifiers = event.modifiers();
                let gesture =
                    SelectionGesture::of(modifiers.shift, modifiers.control || modifiers.platform);
                select(&select_sha, &select_parents, gesture, cx)
            }),
            menu: Box::new(move |_, _, cx| overflow(&overflow_sha, cx)),
            branch: Rc::clone(handlers.on_branch),
            focus: Box::new(move |hovered, window, cx| {
                focus(&focus_sha, *hovered, cx);
                card_hover(&focus_sha, *hovered, window.mouse_position(), cx)
            }),
            moved: Box::new(move |event, _, cx| card_move(&move_sha, true, event.position, cx)),
            context: Box::new(move |event, _, cx| request(&context_sha, event.position, cx)),
            reorder: Box::new(move |drag, _, cx| reorder(&drag.sha, &target_sha, cx)),
            branch_drop: handlers.branch_drop.clone(),
            issue: Rc::clone(handlers.on_issue),
            issue_hover: Rc::clone(handlers.on_issue_hover),
        },
    )
    .relative()
    .children(card)
    .into_any_element()
}

fn issue_panel(card: &GraphIssueCard, handlers: &CommitGraphHandlers) -> Deferred {
    let open = Rc::clone(handlers.on_issue);
    let key = card.key.to_owned();
    let panel = match card.body {
        Some(body) => {
            let target = body.target.clone();
            issue_hovercard(
                body,
                card.sources.as_ref(),
                Box::new(move |_, window, cx| {
                    open(&key, IssueClick::OpenCard(target.clone()), window.mouse_position(), cx)
                }),
            )
            .into_any_element()
        }
        None => issue_hovercard_loading().into_any_element(),
    };
    let on_hover = keyed_hover(handlers.on_issue_hover, card.key);
    hovercard_host(panel, theme::COMMIT_CARD_WIDTH_PX, card.anchor, on_hover, None)
}

fn wip_item(
    props: &CommitGraph,
    handlers: &CommitGraphHandlers,
    worktree: &WorktreeRowView,
    rail: RowRail,
    anchor: Option<usize>,
    hover: Option<&GraphHover>,
) -> AnyElement {
    let select = Rc::clone(handlers.on_uncommitted);
    let open = Rc::clone(handlers.on_open_worktree);
    let target = worktree.path.clone();
    let chosen = target.clone();
    uncommitted_row(
        worktree,
        rail,
        UncommittedRowState {
            selected: props.uncommitted_selected == Some(worktree.path.as_str()),
            anchor,
            hover,
            cursor: props.cursor == Some(worktree.path.as_str()),
            open_pending: props.open_pending,
        },
        props.columns,
        UncommittedRowHandlers {
            select: Box::new(move |_, _, cx| select(&chosen, cx)),
            open: Box::new(move |_, _, cx| open(&target, cx)),
        },
    )
    .into_any_element()
}

fn list(props: &CommitGraph, handlers: &CommitGraphHandlers) -> Stateful<Div> {
    let total = props.model.display_len();
    let window = scrolled_rows(props.scroll, total, theme::COMMIT_ROW_HEIGHT_PX);
    let graph_rows = props.model.rows(window.clone());
    let rows = graph_rows
        .into_iter()
        .map(|row| match row {
            GraphRow::Commit(view, rail) => commit_item(props, handlers, view, rail, props.hover),
            GraphRow::Wip { worktree, rail, anchor } => {
                let hover = props.hover.map(|hover| {
                    if props.uncommitted_selected == Some(worktree.path.as_str()) {
                        hover.exempting_worktree()
                    } else {
                        hover.clone()
                    }
                });
                wip_item(props, handlers, &worktree, rail, anchor, hover.as_ref())
            }
        })
        .collect();
    virtual_list(GRAPH_LIST_ID, props.scroll, total, window, theme::COMMIT_ROW_HEIGHT_PX, rows)
        .role(Role::ListBox)
        .aria_label(copy::COMMIT_LIST_LABEL)
        .debug_selector(|| GRAPH_LIST_SELECTOR.to_owned())
}

pub fn commit_graph(props: &CommitGraph, handlers: &CommitGraphHandlers) -> Div {
    let body = if props.model.is_empty() {
        match props.model.status().line() {
            Some(line) => empty_state(line, None, GRAPH_EMPTY_SELECTOR).p_3().into_any_element(),
            None => div().flex_1().into_any_element(),
        }
    } else {
        list(props, handlers).into_any_element()
    };
    let toggle = props.insights.as_ref().map(|insights| InsightsToggle {
        pressed: insights.state.is_enabled(),
        on_toggle: insights.on_toggle,
    });
    let strip = props.insights.as_ref().and_then(graph_insights);
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(graph_column_header(props.columns, handlers.on_column, toggle.as_ref()))
        .children(strip)
        .child(body)
        .children(props.issue_card.as_ref().map(|card| issue_panel(card, handlers)))
        .children(branch_panel(props, handlers))
}
