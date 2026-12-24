use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, ScrollHandle, SharedString, px};
use gpui_base::v_flex;

use super::popover::{DropdownAlign, dropdown_host};
use super::query_hint::query_hint;
use super::switcher::{SwitcherChoice, choice_row};
use crate::atoms::{
    ActionHandler, action_click, avatar, color_swatch, scrollbar_frame, status_dot, status_square,
};
use crate::element_ids::{
    REPO_PR_QUERY_SUGGESTION_ROWS_ID, REPO_PR_QUERY_SUGGESTIONS_ID, SCROLL_FRAME_SUFFIX,
    repo_pr_query_suggestion_id,
};
use crate::model::{Adornment, QueryHint, ReviewBucket, Suggestion};
use crate::theme;

fn review_swatch(bucket: ReviewBucket) -> u32 {
    let palette = theme::palette();
    match bucket {
        ReviewBucket::Approved => palette.success,
        ReviewBucket::Changes => palette.danger,
        ReviewBucket::Required => palette.warning,
        ReviewBucket::Unreviewed => palette.text_faint,
    }
}

pub fn adornment_element(adornment: &Adornment) -> AnyElement {
    match adornment {
        Adornment::Person { initials, avatar: source } => {
            avatar(initials.clone(), theme::PR_QUERY_SUGGESTION_AVATAR_PX)
                .image(source.clone())
                .into_any_element()
        }
        Adornment::Ci(tone) => status_dot(tone.color()).into_any_element(),
        Adornment::Square(bucket) => status_square(review_swatch(*bucket)).into_any_element(),
        Adornment::Swatch(color) => color_swatch(*color, false).into_any_element(),
    }
}

fn suggestion_row<A: Clone + 'static>(
    index: usize,
    suggestion: &Suggestion,
    highlighted: bool,
    pick: fn(String) -> A,
    on_action: &ActionHandler<A>,
) -> AnyElement {
    let label = SharedString::from(suggestion.label.clone());
    let detail = suggestion.description.map(SharedString::from);
    choice_row(SwitcherChoice {
        id: repo_pr_query_suggestion_id(index),
        leading: suggestion.adornment.as_ref().map(adornment_element),
        title: label.clone(),
        tooltip: label,
        detail,
        meta: suggestion.count.map(|count| SharedString::from(count.to_string())),
        highlighted,
        on_click: Box::new(action_click(on_action, pick(suggestion.label.clone()))),
    })
}

pub struct QueryBoxActions<A> {
    pub pick: fn(String) -> A,
    pub dismiss: A,
    pub replace: fn(Range<usize>, String, String) -> A,
}

pub struct QueryBoxProps<'a> {
    pub suggestions: &'a [Suggestion],
    pub suggestions_open: bool,
    pub highlighted: Option<usize>,
    pub scroll: &'a ScrollHandle,
    pub hint: Option<QueryHint>,
}

pub fn pr_query_box<A: Clone + 'static>(
    search: Div,
    props: QueryBoxProps<'_>,
    actions: QueryBoxActions<A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let QueryBoxActions { pick, dismiss, replace } = actions;
    let QueryBoxProps { suggestions, suggestions_open, highlighted, scroll, hint } = props;
    let panel = suggestions_open.then(|| {
        let rows = v_flex().id(REPO_PR_QUERY_SUGGESTION_ROWS_ID).children(
            suggestions.iter().enumerate().map(|(index, suggestion)| {
                suggestion_row(index, suggestion, highlighted == Some(index), pick, on_action)
            }),
        );
        let frame_id = (ElementId::from(REPO_PR_QUERY_SUGGESTION_ROWS_ID), SCROLL_FRAME_SUFFIX);
        scrollbar_frame(frame_id, scroll, rows)
            .max_h(px(theme::PR_QUERY_SUGGESTIONS_MAX_HEIGHT_PX))
            .flex_none()
            .into_any_element()
    });
    let handler = Rc::clone(on_action);
    let host = dropdown_host(
        REPO_PR_QUERY_SUGGESTIONS_ID,
        search,
        panel,
        theme::PR_QUERY_SUGGESTIONS_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| handler(dismiss.clone(), cx),
    );
    v_flex().gap(px(theme::SPACE_6_PX)).child(host).child(
        v_flex()
            .h(px(theme::PR_QUERY_HINT_HEIGHT_PX))
            .flex_none()
            .overflow_hidden()
            .children(hint.map(|hint| query_hint(&hint, replace, on_action))),
    )
}
