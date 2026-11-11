use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::text_action;
use crate::copy;
use crate::element_ids::{
    REPOSITORY_SIDEBAR_SCROLL_ID, REPOSITORY_SIDEBAR_SELECTOR, SIDEBAR_EMPTY_SELECTOR,
    SIDEBAR_TOGGLE_ID,
};
use crate::model::{RefGroup, RefSection, SplitLayout};
use crate::molecules::{ContextRequest, empty_state, panel_header, ref_row, untitled_panel_header};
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
        .child(panel_header(section.kind.title()))
        .children(section.groups.iter().map(|entry| group(entry, selected, on_select, on_context)))
}

pub fn repository_sidebar(
    filter: Div,
    sections: &[RefSection],
    selected: Option<&str>,
    on_select: &SelectRef,
    on_context: &ContextRequest,
    layout: &SplitLayout,
    on_toggle: &ToggleSidebar,
) -> Div {
    let handler = Rc::clone(on_toggle);
    let toggle = text_action(
        SIDEBAR_TOGGLE_ID,
        if layout.is_collapsed() { copy::SIDEBAR_EXPAND } else { copy::SIDEBAR_COLLAPSE },
        true,
        move |_, _, cx| handler(cx),
    );
    let frame = div()
        .debug_selector(|| REPOSITORY_SIDEBAR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .w(px(layout.rendered_width()))
        .h_full()
        .bg(rgb(theme::palette().panel_background));
    if layout.is_collapsed() {
        return frame.child(untitled_panel_header().child(toggle));
    }
    let body = if sections.is_empty() {
        empty_state(copy::SIDEBAR_EMPTY, Some(copy::SIDEBAR_EMPTY_DETAIL), SIDEBAR_EMPTY_SELECTOR)
            .px(px(theme::PANEL_PADDING_X_PX))
            .into_any_element()
    } else {
        scroll_body()
            .children(sections.iter().map(|entry| section(entry, selected, on_select, on_context)))
            .into_any_element()
    };
    frame
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .child(div().flex_1().child(filter))
                .child(toggle),
        )
        .child(body)
}

fn scroll_body() -> Stateful<Div> {
    div().id(REPOSITORY_SIDEBAR_SCROLL_ID).flex_1().min_h_0().overflow_y_scroll().flex().flex_col()
}
