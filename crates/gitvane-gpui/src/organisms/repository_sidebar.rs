use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, ScrollHandle, SharedString, Stateful, div, px, rgb};

use crate::atoms::{SurfaceVariant, surface};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_SIDEBAR_SCROLL_ID, REPOSITORY_SIDEBAR_SELECTOR, SIDEBAR_EMPTY_SELECTOR,
    SIDEBAR_SECTION_PREFIX, SIDEBAR_STICKY_SECTION_PREFIX,
};
use crate::model::{HeadChip, RefGroup, RefSection, RefSectionKind, SplitLayout, sticky_section};
use crate::molecules::{
    ContextRequest, empty_state, head_chip, ref_row, section_header, sidebar_header,
};
use crate::theme;

pub type SelectRef = Rc<dyn Fn(&str, &mut App)>;
pub type ToggleSidebar = Rc<dyn Fn(&mut App)>;
pub type ToggleSection = Rc<dyn Fn(RefSectionKind, &mut App)>;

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

fn header(
    prefix: &'static str,
    index: usize,
    section: &RefSection,
    expanded: bool,
    on_toggle: &ToggleSection,
) -> Stateful<Div> {
    let toggle = Rc::clone(on_toggle);
    let kind = section.kind;
    section_header(
        prefix,
        index,
        section.kind.title(),
        section.row_count().to_string(),
        expanded,
        move |_, _, cx| toggle(kind, cx),
    )
}

fn section(
    index: usize,
    section: &RefSection,
    expanded: bool,
    selected: Option<&str>,
    actions: &SidebarActions,
) -> Div {
    div()
        .flex()
        .flex_col()
        .child(header(SIDEBAR_SECTION_PREFIX, index, section, expanded, &actions.toggle_section))
        .when(expanded, |body| {
            body.children(
                section
                    .groups
                    .iter()
                    .map(|entry| group(entry, selected, &actions.select, &actions.context)),
            )
        })
}

fn sticky_header(frame: &SidebarFrame, actions: &SidebarActions) -> Option<Div> {
    let tops = (0..frame.sections.len())
        .map(|index| frame.scroll.bounds_for_item(index).map(|bounds| f32::from(bounds.origin.y)))
        .collect::<Option<Vec<f32>>>()?;
    let viewport_top = f32::from(frame.scroll.bounds().origin.y);
    let sticky = sticky_section(&tops, viewport_top, theme::SECTION_HEADER_HEIGHT_PX)?;
    let entry = frame.sections.get(sticky.index)?;
    let expanded = !frame.collapsed_sections.contains(&entry.kind);
    Some(
        div()
            .absolute()
            .top(px(sticky.offset_px))
            .left_0()
            .right_0()
            .h(px(theme::SECTION_HEADER_HEIGHT_PX))
            .bg(rgb(theme::palette().panel_background))
            .border_b_1()
            .border_color(rgb(theme::palette().border))
            .child(header(
                SIDEBAR_STICKY_SECTION_PREFIX,
                sticky.index,
                entry,
                expanded,
                &actions.toggle_section,
            )),
    )
}

pub struct SidebarActions {
    pub select: SelectRef,
    pub context: ContextRequest,
    pub toggle: ToggleSidebar,
    pub new_branch: ToggleSidebar,
    pub toggle_section: ToggleSection,
}

pub struct SidebarFrame<'a> {
    pub name: Option<&'a str>,
    pub chip: Option<&'a HeadChip>,
    pub sections: &'a [RefSection],
    pub selected: Option<&'a str>,
    pub layout: &'a SplitLayout,
    pub scroll: &'a ScrollHandle,
    pub collapsed_sections: &'a HashSet<RefSectionKind>,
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
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(scroll_body(frame.scroll).pb(px(theme::SIDEBAR_BOTTOM_PADDING_PX)).children(
                frame.sections.iter().enumerate().map(|(index, entry)| {
                    let expanded = !frame.collapsed_sections.contains(&entry.kind);
                    section(index, entry, expanded, frame.selected, actions)
                }),
            ))
            .children(sticky_header(frame, actions))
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

fn scroll_body(handle: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(REPOSITORY_SIDEBAR_SCROLL_ID)
        .track_scroll(handle)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
}
