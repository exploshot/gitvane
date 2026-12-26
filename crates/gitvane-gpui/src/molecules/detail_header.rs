use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px};
use gpui_base::h_flex;

use crate::theme;

pub struct DetailHeader {
    pub key: Option<AnyElement>,
    pub title: SharedString,
    pub state: Option<AnyElement>,
    pub actions: AnyElement,
    pub close: Option<AnyElement>,
    pub page: bool,
}

pub fn detail_header(header: DetailHeader) -> Div {
    let DetailHeader { key, title, state, actions, close, page } = header;
    let title = div()
        .min_w_0()
        .text_size(px(if page {
            theme::sized(theme::TYPE_PAGE_TITLE_PX)
        } else {
            theme::sized(theme::TYPE_PANE_TITLE_PX)
        }))
        .line_height(gpui::relative(theme::DETAIL_SUBJECT_LINE_HEIGHT))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title);
    if page {
        let beside_title = |part: AnyElement| {
            h_flex()
                .flex_none()
                .h(px(theme::sized(theme::TYPE_PAGE_TITLE_PX) * theme::DETAIL_SUBJECT_LINE_HEIGHT))
                .child(part)
        };
        return h_flex()
            .items_start()
            .gap_2()
            .child(
                h_flex()
                    .items_start()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .children(key.map(beside_title))
                    .child(title)
                    .children(state.map(beside_title)),
            )
            .child(actions)
            .children(close);
    }
    layout::column(layout::COMPACT)
        .child(
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    layout::wrap(layout::NORMAL)
                        .items_center()
                        .min_w_0()
                        .flex_1()
                        .child(
                            layout::inline(layout::NORMAL)
                                .items_center()
                                .flex_grow(1.0)
                                .children(key)
                                .children(state),
                        )
                        .child(actions),
                )
                .children(close),
        )
        .child(title)
}
