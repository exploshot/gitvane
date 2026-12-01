use std::ops::Range;

use gpui::prelude::*;
use gpui::{Div, px, rgb};
use gpui_base::h_flex;

use crate::atoms::{ActionHandler, action_click, mono_text, muted_text, text_action};
use crate::copy;
use crate::element_ids::REPO_PR_QUERY_FIX_ID;
use crate::model::{HintProblem, QueryHint};
use crate::theme;

pub fn query_hint<A: Clone + 'static>(
    hint: &QueryHint,
    replace: fn(Range<usize>, String) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let token_color = theme::query_invalid_color();
    let problem = match &hint.problem {
        HintProblem::UnknownQualifier(name) => h_flex()
            .gap(px(theme::PR_QUERY_HINT_GAP_PX))
            .child(muted_text(copy::PR_QUERY_HINT_UNKNOWN))
            .child(mono_text(name.clone(), token_color)),
        HintProblem::InvalidValue(value) => h_flex()
            .gap(px(theme::PR_QUERY_HINT_GAP_PX))
            .child(mono_text(value.clone(), token_color))
            .child(muted_text(copy::PR_QUERY_HINT_INVALID)),
    };
    let suggestion = hint.fix.as_ref().map(|fix| {
        h_flex()
            .gap(px(theme::PR_QUERY_HINT_GAP_PX))
            .child(muted_text(copy::PR_QUERY_HINT_DID_YOU_MEAN))
            .child(text_action(
                REPO_PR_QUERY_FIX_ID,
                fix.replacement.clone(),
                true,
                action_click(on_action, replace(fix.span.clone(), fix.replacement.clone())),
            ))
            .child(muted_text(copy::PR_QUERY_HINT_QUESTION))
    });
    h_flex()
        .flex_wrap()
        .items_center()
        .gap(px(theme::PR_QUERY_HINT_GAP_PX))
        .px(px(theme::PR_QUERY_HINT_PADDING_X_PX))
        .py(px(theme::PR_QUERY_HINT_PADDING_Y_PX))
        .rounded_md()
        .bg(theme::palette().failed_bg.rgba())
        .text_color(rgb(theme::palette().text_muted))
        .child(problem)
        .children(suggestion)
        .child(muted_text(copy::PR_QUERY_HINT_IGNORED))
}
