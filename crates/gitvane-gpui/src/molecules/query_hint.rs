use crate::molecules::content_layout as layout;
use crate::symbols;
use std::ops::Range;

use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use gpui_base::h_flex;

use crate::atoms::{ActionHandler, action_click, mono_text, muted_text, press, text_action};
use crate::copy;
use crate::element_ids::REPO_PR_QUERY_FIX_ID;
use crate::model::{HintProblem, QueryHint};
use crate::theme::{self, ThemeStyle};

fn hint_text(text: impl Into<SharedString>) -> Div {
    div().type_primary().text_color(rgb(theme::query_invalid_color())).child(text.into())
}

pub fn query_hint<A: Clone + 'static>(
    hint: &QueryHint,
    replace: fn(Range<usize>, String, String) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let token_color = theme::query_invalid_color();
    let problem = match &hint.problem {
        HintProblem::UnknownQualifier(name) => layout::inline(px(theme::SPACE_6_PX))
            .child(hint_text(copy::PR_QUERY_HINT_UNKNOWN))
            .child(mono_text(name.clone(), token_color)),
        HintProblem::InvalidValue(value) => layout::inline(px(theme::SPACE_6_PX))
            .child(mono_text(value.clone(), token_color))
            .child(hint_text(copy::PR_QUERY_HINT_INVALID)),
        HintProblem::TermLimit => layout::inline(px(theme::SPACE_6_PX))
            .child(muted_text(copy::pr_query_term_limit(crate::model::MAX_QUERY_TERMS))),
    };
    let suggestion = hint.fix.as_ref().map(|fix| {
        layout::inline(px(theme::SPACE_6_PX))
            .child(hint_text(copy::PR_QUERY_HINT_DID_YOU_MEAN))
            .child(
                h_flex()
                    .items_center()
                    .child(text_action(
                        REPO_PR_QUERY_FIX_ID,
                        fix.replacement.clone(),
                        press(action_click(
                            on_action,
                            replace(
                                fix.span.clone(),
                                fix.original.clone(),
                                fix.replacement.clone(),
                            ),
                        )),
                    ))
                    .child(hint_text(symbols::PR_QUERY_HINT_QUESTION)),
            )
    });
    h_flex()
        .size_full()
        .whitespace_nowrap()
        .items_center()
        .gap(px(theme::SPACE_6_PX))
        .px(px(theme::SPACE_10_PX))
        .radius_md()
        .bg(theme::palette().danger_soft.rgba())
        .text_color(rgb(theme::query_invalid_color()))
        .child(problem.min_w_0().overflow_hidden())
        .children(suggestion.map(|suggestion| suggestion.flex_none()))
        .when(hint.problem != HintProblem::TermLimit, |this| {
            this.child(muted_text(copy::PR_QUERY_HINT_IGNORED).min_w_0().truncate())
        })
}
