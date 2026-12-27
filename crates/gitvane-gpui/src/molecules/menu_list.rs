use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, FocusHandle, ScrollHandle, SharedString, Window, div, px};
use gpui_base::v_flex;

use crate::atoms::{scrollbar_frame, steady_scrollbar_frame};
use crate::element_ids::SCROLL_FRAME_SUFFIX;
use crate::molecules::content_layout as layout;
use crate::theme;

#[derive(Default)]
struct MenuListState {
    scroll: ScrollHandle,
    rows: Vec<FocusHandle>,
    revealed: Option<usize>,
}

#[derive(IntoElement)]
struct MenuList {
    id: SharedString,
    rows: Vec<AnyElement>,
    highlighted: Option<usize>,
    fill: bool,
}

impl RenderOnce for MenuList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::from(self.id);
        let state = window.use_keyed_state(id.clone(), cx, |_, _| MenuListState::default());
        let count = self.rows.len();
        let handles = state.update(cx, |state, cx| {
            state.rows.resize_with(count, || cx.focus_handle());
            state.rows.clone()
        });
        let focused = handles.iter().position(|row| row.contains_focused(window, cx));
        let target = focused.or(self.highlighted);
        let scroll = state.update(cx, |state, _| {
            if target.is_some() && state.scroll.children_count() == 0 {
                window.request_animation_frame();
            } else if state.revealed != target {
                state.revealed = target;
                target.iter().for_each(|index| state.scroll.scroll_to_item(*index));
            }
            state.scroll.clone()
        });
        let rows = v_flex().id(id.clone()).children(
            handles
                .into_iter()
                .zip(self.rows)
                .map(|(handle, row)| div().flex_none().track_focus(&handle).child(row)),
        );
        match self.fill {
            true => steady_scrollbar_frame(
                (id, SCROLL_FRAME_SUFFIX),
                &scroll,
                rows.gap(layout::COMPACT),
            ),
            false => scrollbar_frame((id, SCROLL_FRAME_SUFFIX), &scroll, rows)
                .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
                .flex_none(),
        }
    }
}

pub fn menu_list(
    id: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    highlighted: Option<usize>,
) -> AnyElement {
    MenuList { id: id.into(), rows, highlighted, fill: false }.into_any_element()
}

pub fn fill_list(
    id: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    highlighted: Option<usize>,
) -> AnyElement {
    MenuList { id: id.into(), rows, highlighted, fill: true }.into_any_element()
}
