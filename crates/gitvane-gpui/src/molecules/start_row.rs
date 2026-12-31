use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful};

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, action_click, button, icon, muted_text, press,
    tab_reachable,
};
use crate::molecules::content_layout as layout;
use crate::molecules::outlined_card;
use crate::theme;

pub fn start_button<A: Clone + 'static>(
    id: &'static str,
    label: impl Into<SharedString>,
    action: A,
    on_action: &ActionHandler<A>,
) -> Stateful<Div> {
    let pressed = press(action_click(on_action, action));
    tab_reachable(button(ButtonKind::Secondary, id, label, pressed))
}

pub fn start_row(
    symbol: IconName,
    title: impl Into<SharedString>,
    line: impl Into<SharedString>,
    action: Stateful<Div>,
) -> Div {
    outlined_card().p_3().child(
        layout::inline(layout::NORMAL)
            .child(icon(symbol, theme::palette().accent))
            .child(
                layout::column(layout::COMPACT)
                    .flex_1()
                    .min_w_0()
                    .child(title.into())
                    .child(muted_text(line)),
            )
            .child(action),
    )
}
