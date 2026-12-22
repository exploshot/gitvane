use gpui::prelude::*;
use gpui::{Div, ElementId, ScrollHandle, SharedString, div, px, rgb};

use crate::atoms::{
    ScrollRegion, TextInput, diff_line, flow_rows, flow_window, flow_window_after, muted_text,
    scrollbar_frame, section_title,
};
use crate::copy;
use crate::element_ids::SCROLL_FRAME_SUFFIX;
use crate::model::{PaneText, RowHeights};
use crate::theme;
use gpui_base::v_flex;

pub fn conflict_editor_pane(id: SharedString, title: &'static str, field: TextInput) -> Div {
    pane_frame(title, scrolling(id, field))
}

pub fn conflict_pane(
    id: SharedString,
    title: &'static str,
    text: Option<&PaneText>,
    scroll: &ScrollHandle,
) -> Div {
    let note = |line: &'static str| div().p_2().child(muted_text(line));
    let body = match text {
        None => note(copy::CONFLICT_UNDECIDED),
        Some(PaneText::Absent) => note(copy::CONFLICT_ABSENT),
        Some(PaneText::Binary) => note(copy::CONFLICT_BINARY),
        Some(PaneText::Lines(lines)) => {
            let total = lines.len().min(theme::CONFLICT_PANE_MAX_LINES);
            let omitted = lines.len() - total;
            let heights = RowHeights::uniform(total, theme::ROW_H_DENSE_PX);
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

fn pane_frame(title: &'static str, body: impl IntoElement) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(div().px_2().py_1().child(section_title(title)))
        .child(v_flex().h(px(theme::CONFLICT_PANES_HEIGHT_PX)).child(body))
}
