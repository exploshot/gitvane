use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, ElementId, ScrollHandle, SharedString, Stateful, Window, div, px, rgb,
};

use crate::atoms::{
    IconName, ScrollRegion, TextInput, TooltipExt, diff_line, flow_rows, flow_window,
    flow_window_after, hover_wash, icon, muted_text, press, pressable, scrollbar_frame,
    section_title, selected_wash, status_code,
};
use crate::copy;
use crate::element_ids::SCROLL_FRAME_SUFFIX;
use crate::model::{PaneText, RowHeights, StatusCode};
use crate::theme;
use gpui_base::v_flex;

pub fn conflict_file_row(
    id: impl Into<ElementId>,
    label: SharedString,
    resolved: bool,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let selector = id.clone();
    let row = div()
        .flex()
        .items_center()
        .w_full()
        .h(px(theme::sized(theme::ROW_H_DENSE_PX)))
        .gap(px(theme::SPACE_6_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .child(status_code(StatusCode::Conflicted))
        .child(
            div().flex_1().min_w_0().truncate().font_family(theme::MONO_FONT_FAMILY).child(label),
        )
        .children(resolved.then(|| icon(IconName::Check, theme::palette().success)));
    let row = pressable(selected_wash(row, selected), id, press(on_click))
        .debug_selector(move || selector.to_string());
    if selected { row } else { hover_wash(row) }
}

pub fn conflict_editor_pane(title: impl Into<SharedString>, field: TextInput) -> Div {
    let body = div()
        .flex_1()
        .min_h_0()
        .bg(rgb(theme::palette().diff_surface))
        .child(field.fill_height().embedded());
    pane_frame(title, body)
}

pub fn conflict_pane(
    id: SharedString,
    title: impl Into<SharedString>,
    text: Option<&PaneText>,
    scroll: &ScrollHandle,
) -> Div {
    let note = |line: SharedString| div().p_2().child(muted_text(line));
    let body = match text {
        None => note(copy::CONFLICT_UNDECIDED.into()),
        Some(PaneText::Absent) => note(copy::CONFLICT_ABSENT.into()),
        Some(PaneText::Binary) => note(copy::CONFLICT_BINARY.into()),
        Some(PaneText::Lines(lines)) => {
            let total = lines.len().min(theme::CONFLICT_PANE_MAX_LINES);
            let omitted = lines.len() - total;
            let heights = RowHeights::uniform(total, theme::sized(theme::ROW_H_DENSE_PX));
            let window = if omitted == 0 {
                flow_window(scroll, &heights)
            } else {
                flow_window_after(scroll, &heights, 0.0)
            };
            let rows = lines[window.clone()]
                .iter()
                .map(|line| {
                    div()
                        .h_full()
                        .flex()
                        .child(diff_line(
                            &[line.number],
                            Some(line.origin),
                            false,
                            SharedString::from(line.text.clone()),
                            &line.emphasis,
                        ))
                        .into_any_element()
                })
                .collect();
            let scroller = div()
                .id(ElementId::from(id.clone()))
                .child(flow_rows(&heights, window, rows))
                .children((omitted > 0).then(|| {
                    div()
                        .p_2()
                        .child(muted_text(SharedString::from(copy::conflict_truncated(omitted))))
                }));
            let frame_id = (ElementId::from(id), SCROLL_FRAME_SUFFIX);
            return pane_frame(title, scrollbar_frame(frame_id, scroll, scroller));
        }
    };
    pane_frame(title, scrolling(id, body))
}

fn scrolling(id: SharedString, body: impl IntoElement) -> impl IntoElement {
    div().flex_1().min_h_0().scroll_y(ElementId::from(id)).child(body)
}

fn pane_frame(title: impl Into<SharedString>, body: impl IntoElement) -> Div {
    let title: SharedString = title.into();
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .id(title.clone())
                .px_2()
                .py_1()
                .hint(title.clone())
                .child(section_title(title).truncate()),
        )
        .child(v_flex().flex_1().min_h_0().child(body))
}
