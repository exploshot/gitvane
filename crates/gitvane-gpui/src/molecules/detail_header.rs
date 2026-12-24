use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div};
use gpui_base::h_flex;

pub struct DetailHeader {
    pub key: Option<AnyElement>,
    pub title: AnyElement,
    pub state: Option<AnyElement>,
    pub actions: AnyElement,
    pub close: Option<AnyElement>,
}

pub fn detail_header(header: DetailHeader) -> Div {
    let DetailHeader { key, title, state, actions, close } = header;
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
