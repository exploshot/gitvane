use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{SurfaceVariant, surface};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_SIDEBAR_SCROLL_ID, REPOSITORY_SIDEBAR_SELECTOR, SIDEBAR_EMPTY_SELECTOR,
};
use crate::model::{HeadChip, RefGroup, RefSection, SplitLayout};
use crate::molecules::{
    ContextRequest, empty_state, head_chip, ref_row, section_header, sidebar_header,
};
use crate::theme;

pub type SelectRef = Rc<dyn Fn(&str, &mut App)>;
pub type ToggleSidebar = Rc<dyn Fn(&mut App)>;

fn group(
    group: &RefGroup,
    selected: Option<&str>,
    on_select: &SelectRef,
    on_context: &ContextRequest,
) -> Div {
    let indented = group.heading.is_some();
    div()
        .flex()
        .flex_col()
        .children(group.heading.as_ref().map(|heading| {
            div()
                .px(px(theme::PANEL_PADDING_X_PX))
                .py_1()
                .text_xs()
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(heading.clone()))
        }))
        .children(group.rows.iter().map(|row| {
            let handler = Rc::clone(on_select);
            let request = Rc::clone(on_context);
            let (id, context_id) = (row.id.clone(), row.id.clone());
            ref_row(
                row,
                selected == Some(row.id.as_str()),
                indented,
                move |_, _, cx| handler(&id, cx),
                move |event, _, cx| request(&context_id, event.position, cx),
            )
        }))
}

fn section(
    section: &RefSection,
    selected: Option<&str>,
    on_select: &SelectRef,
    on_context: &ContextRequest,
) -> Div {
    div()
        .flex()
        .flex_col()
        .child(section_header(section.kind.title(), section.row_count().to_string()))
        .children(section.groups.iter().map(|entry| group(entry, selected, on_select, on_context)))
}

pub struct SidebarActions {
    pub select: SelectRef,
    pub context: ContextRequest,
    pub toggle: ToggleSidebar,
    pub new_branch: ToggleSidebar,
}

pub struct SidebarFrame<'a> {
    pub name: Option<&'a str>,
    pub chip: Option<&'a HeadChip>,
    pub sections: &'a [RefSection],
    pub selected: Option<&'a str>,
    pub layout: &'a SplitLayout,
}

pub fn repository_sidebar(filter: Div, frame: &SidebarFrame, actions: &SidebarActions) -> Div {
    let collapsed = frame.layout.is_collapsed();
    let toggle = Rc::clone(&actions.toggle);
    let new_branch = Rc::clone(&actions.new_branch);
    let header = sidebar_header(
        frame.name,
        collapsed,
        frame.chip.is_some(),
        move |_, _, cx| toggle(cx),
        move |_, _, cx| new_branch(cx),
    );
    let shell = surface(SurfaceVariant::Island)
        .debug_selector(|| REPOSITORY_SIDEBAR_SELECTOR.to_owned())
        .flex_none()
        .w(px(frame.layout.rendered_width()))
        .h_full()
        .child(header);
    if collapsed {
        return shell;
    }
    let body = if frame.sections.is_empty() {
        empty_state(copy::SIDEBAR_EMPTY, Some(copy::SIDEBAR_EMPTY_DETAIL), SIDEBAR_EMPTY_SELECTOR)
            .px(px(theme::PANEL_PADDING_X_PX))
            .into_any_element()
    } else {
        scroll_body()
            .pb(px(theme::SIDEBAR_BOTTOM_PADDING_PX))
            .children(
                frame
                    .sections
                    .iter()
                    .map(|entry| section(entry, frame.selected, &actions.select, &actions.context)),
            )
            .into_any_element()
    };
    shell
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(theme::SIDEBAR_BLOCK_GAP_PX))
                .p(px(theme::SIDEBAR_BLOCK_PADDING_PX))
                .border_b_1()
                .border_color(rgb(theme::palette().border))
                .children(frame.chip.map(|chip| {
                    let select = Rc::clone(&actions.select);
                    let id = chip.id.clone();
                    head_chip(chip, move |_, _, cx| select(&id, cx))
                }))
                .child(filter),
        )
        .child(body)
}

fn scroll_body() -> Stateful<Div> {
    div().id(REPOSITORY_SIDEBAR_SCROLL_ID).flex_1().min_h_0().overflow_y_scroll().flex().flex_col()
}
