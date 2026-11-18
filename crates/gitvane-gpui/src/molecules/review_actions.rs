use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ClickHandler, compact_button, text_tooltip};
use crate::element_ids::verdict_id;
use crate::model::ReviewVerdict;

pub struct VerdictControl {
    pub verdict: ReviewVerdict,
    pub blocked: Option<&'static str>,
}

pub fn review_actions(
    prefix: &'static str,
    controls: &[VerdictControl],
    on_pick: impl Fn(ReviewVerdict) -> ClickHandler,
) -> Div {
    div().flex().flex_wrap().gap_2().children(controls.iter().map(|control| {
        let id = verdict_id(prefix, control.verdict.slug());
        let selector = id.to_string();
        compact_button(
            id,
            control.verdict.label(),
            control.blocked.is_none(),
            on_pick(control.verdict),
        )
        .debug_selector(move || selector.clone())
        .when_some(control.blocked, |button, reason| button.tooltip(text_tooltip(reason)))
    }))
}
