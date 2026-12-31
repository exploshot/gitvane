use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Window, div};
use texts::Caption;

use crate::atoms::{TooltipExt, muted_text, press_if, toggle};
use crate::copy;

pub fn review_mark_toggle(
    id: impl Into<ElementId>,
    on: bool,
    enabled: bool,
    hint: Option<Caption>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(muted_text(copy::REVIEW_MARK_LABEL))
        .child(
            toggle(id, on, press_if(enabled, on_click))
                .when_some(hint, |toggle, hint| toggle.hint(hint)),
        )
}
