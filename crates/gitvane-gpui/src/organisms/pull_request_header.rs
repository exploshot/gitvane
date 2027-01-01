use crate::molecules::content_layout as layout;
use crate::symbols;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, MouseDownEvent, SharedString, Window, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, count_badge, press, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{PR_HEADER_OVERFLOW_ID, PR_HEADER_SCOPE_ID};
use crate::molecules::{
    DropdownAlign, OverflowItem, OverflowMenu, Segment, SwitcherChoice, SwitcherPanel, choice_row,
    dropdown_host, open_on_arrows, overflow_menu, segmented_control, switcher_panel,
};
use crate::theme;
use gpui_base::h_flex;

pub struct MenuActions<A> {
    pub open: A,
    pub close: A,
}

pub struct ScopeRow<A> {
    pub id: SharedString,
    pub title: SharedString,
    pub meta: Option<SharedString>,
    pub leading: Option<AnyElement>,
    pub active: bool,
    pub select: A,
    pub remove: Option<(SharedString, A)>,
}

pub struct HeaderScope<A> {
    pub label: SharedString,
    pub rows: Vec<ScopeRow<A>>,
    pub open: bool,
    pub actions: MenuActions<A>,
}

pub struct HeaderDropdown<A> {
    pub id: &'static str,
    pub label: SharedString,
    pub badge: Option<usize>,
    pub align: DropdownAlign,
    pub width_px: f32,
    pub panel: Option<AnyElement>,
    pub actions: MenuActions<A>,
}

pub struct HeaderOverflow<A> {
    pub items: Vec<OverflowItem>,
    pub open: bool,
    pub actions: MenuActions<A>,
}

pub struct PullRequestHeader<A> {
    pub title: ::texts::Text,
    pub count: Option<usize>,
    pub search: AnyElement,
    pub sync: AnyElement,
    pub overflow: HeaderOverflow<A>,
    pub scope: HeaderScope<A>,
    pub states: Option<Vec<Segment>>,
    pub filters: HeaderDropdown<A>,
    pub sort: Option<HeaderDropdown<A>>,
}

fn toggle<A: Clone + 'static>(
    open: bool,
    actions: &MenuActions<A>,
    on_action: &ActionHandler<A>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    action_click(on_action, if open { actions.close.clone() } else { actions.open.clone() })
}

fn dismiss<A: Clone + 'static>(
    actions: MenuActions<A>,
    on_action: &ActionHandler<A>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(on_action);
    move |_, _, cx| handler(actions.close.clone(), cx)
}

fn dropdown<A: Clone + 'static>(spec: HeaderDropdown<A>, on_action: &ActionHandler<A>) -> Div {
    let HeaderDropdown { id, label, badge, align, width_px, panel, actions } = spec;
    let open = panel.is_some();
    let on_click = Box::new(toggle(open, &actions, on_action));
    let control = button(ButtonKind::Secondary, id, label, Some(on_click));
    let trigger = layout::inline(layout::COMPACT)
        .child(open_on_arrows(control, open, toggle(open, &actions, on_action)))
        .children(badge.filter(|count| *count > 0).map(|count| count_badge(count.to_string())));
    dropdown_host(id, trigger, panel, width_px, align, dismiss(actions, on_action))
}

fn scope_row<A: Clone + 'static>(row: ScopeRow<A>, on_action: &ActionHandler<A>) -> AnyElement {
    let ScopeRow { id, title, meta, leading, active, select, remove } = row;
    let choice = choice_row(SwitcherChoice {
        id,
        leading,
        tooltip: title.clone(),
        title,
        detail: None,
        meta,
        highlighted: active,
        on_click: Box::new(action_click(on_action, select)),
    });
    let remove = remove.map(|(id, action)| {
        text_action(id, symbols::PR_VIEW_REMOVE, press(action_click(on_action, action)))
    });
    h_flex().child(div().flex_1().child(choice)).children(remove).into_any_element()
}

fn scope<A: Clone + 'static>(spec: HeaderScope<A>, on_action: &ActionHandler<A>) -> Div {
    let HeaderScope { label, rows, open, actions } = spec;
    dropdown(
        HeaderDropdown {
            id: PR_HEADER_SCOPE_ID,
            label,
            badge: None,
            align: DropdownAlign::Start,
            width_px: theme::MENU_WIDTH_PX,
            panel: open.then(|| {
                switcher_panel(SwitcherPanel {
                    title: Some(copy::COMMON_VIEW_ANSICHT.into()),
                    search: None,
                    rows: rows.into_iter().map(|row| scope_row(row, on_action)).collect(),
                    highlighted: None,
                    empty: copy::PR_FACET_EMPTY.into(),
                    footer: Vec::new(),
                })
            }),
            actions,
        },
        on_action,
    )
}

fn overflow<A: Clone + 'static>(
    spec: HeaderOverflow<A>,
    on_action: &ActionHandler<A>,
) -> Option<Div> {
    let HeaderOverflow { items, open, actions } = spec;
    overflow_menu(
        OverflowMenu {
            trigger_id: PR_HEADER_OVERFLOW_ID,
            tooltip: copy::COMMON_MORE_MEHR.into(),
            items,
            open,
            focus: None,
        },
        Box::new(toggle(open, &actions, on_action)),
        dismiss(actions, on_action),
    )
}

pub fn pull_request_header<A: Clone + 'static>(
    header: PullRequestHeader<A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let PullRequestHeader {
        title,
        count,
        search,
        sync,
        overflow: more,
        scope: scope_spec,
        states,
        filters,
        sort,
    } = header;
    layout::column(layout::NORMAL)
        .child(
            layout::inline(layout::NORMAL)
                .items_start()
                .child(
                    layout::inline(layout::NORMAL)
                        .h(px(theme::sized(theme::CONTROL_H_PX)))
                        .child(section_title(title))
                        .children(count.map(|count| count_badge(count.to_string()))),
                )
                .child(layout::flexible().child(search))
                .child(
                    layout::inline(layout::NORMAL)
                        .h(px(theme::sized(theme::CONTROL_H_PX)))
                        .child(sync),
                )
                .children(overflow(more, on_action).map(|menu| {
                    layout::inline(layout::NORMAL)
                        .h(px(theme::sized(theme::CONTROL_H_PX)))
                        .child(menu)
                })),
        )
        .child(
            layout::inline(layout::NORMAL)
                .child(scope(scope_spec, on_action))
                .children(states.map(segmented_control))
                .child(dropdown(filters, on_action))
                .child(div().flex_1())
                .children(sort.map(|sort| dropdown(sort, on_action))),
        )
}
