use gpui::prelude::*;
use gpui::{AnyElement, App, Div, MouseDownEvent, SharedString, Window, div};

use crate::atoms::{ButtonKind, ClickHandler, button, count_badge, section_title};
use crate::copy;
use crate::element_ids::PR_HEADER_OVERFLOW_ID;
use crate::molecules::{
    DropdownAlign, OverflowItem, OverflowMenu, Segment, dropdown_host, overflow_menu,
    segmented_control,
};
use gpui_base::{h_flex, v_flex};

pub type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

pub struct HeaderDropdown {
    pub id: &'static str,
    pub label: SharedString,
    pub badge: Option<usize>,
    pub align: DropdownAlign,
    pub width_px: f32,
    pub panel: Option<AnyElement>,
    pub on_toggle: ClickHandler,
    pub on_dismiss: DismissHandler,
}

pub struct HeaderOverflow {
    pub items: Vec<OverflowItem>,
    pub open: bool,
    pub on_toggle: ClickHandler,
    pub on_dismiss: DismissHandler,
}

pub struct PullRequestHeader {
    pub title: &'static str,
    pub count: Option<usize>,
    pub search: AnyElement,
    pub sync: AnyElement,
    pub overflow: HeaderOverflow,
    pub scope: HeaderDropdown,
    pub states: Option<Vec<Segment>>,
    pub filters: HeaderDropdown,
    pub sort: Option<HeaderDropdown>,
}

fn dropdown(spec: HeaderDropdown) -> Div {
    let HeaderDropdown { id, label, badge, align, width_px, panel, on_toggle, on_dismiss } = spec;
    let trigger = h_flex()
        .gap_1()
        .child(button(ButtonKind::Secondary, id, label, Some(on_toggle)))
        .children(badge.filter(|count| *count > 0).map(|count| count_badge(count.to_string())));
    dropdown_host(id, trigger, panel, width_px, align, on_dismiss)
}

fn overflow(spec: HeaderOverflow) -> Option<Div> {
    let HeaderOverflow { items, open, on_toggle, on_dismiss } = spec;
    overflow_menu(
        OverflowMenu {
            trigger_id: PR_HEADER_OVERFLOW_ID,
            tooltip: copy::PR_HEADER_MORE,
            items,
            open,
            focus: None,
        },
        on_toggle,
        on_dismiss,
    )
}

pub fn pull_request_header(header: PullRequestHeader) -> Div {
    let PullRequestHeader {
        title,
        count,
        search,
        sync,
        overflow: more,
        scope,
        states,
        filters,
        sort,
    } = header;
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(section_title(title))
                        .children(count.map(|count| count_badge(count.to_string()))),
                )
                .child(div().flex_1().min_w_0().child(search))
                .child(sync)
                .children(overflow(more)),
        )
        .child(
            h_flex()
                .gap_2()
                .child(dropdown(scope))
                .children(states.map(segmented_control))
                .child(dropdown(filters))
                .child(div().flex_1())
                .children(sort.map(dropdown)),
        )
}
