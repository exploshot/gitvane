use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};
use gpui_base::{h_flex, v_flex};

use super::filter_chip::{ChipFlags, filter_chip};
use super::popover::{DropdownAlign, dropdown_host};
use super::query_hint::query_hint;
use super::switcher::{SwitcherChoice, choice_row};
use crate::atoms::{
    ActionHandler, action_click, avatar, color_swatch, muted_text, press, status_dot,
    status_square, text_action,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_QUERY_CLEAR_ID, REPO_PR_QUERY_NO_FILTERS_SELECTOR, REPO_PR_QUERY_SUGGESTIONS_ID,
    repo_pr_query_chip_id, repo_pr_query_suggestion_id,
};
use crate::model::{
    Adornment, PullRequestFilter, RepositoryPullRequestsModel, ReviewBucket, Suggestion,
};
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

fn chip_row<A: Clone + 'static>(
    filter: &PullRequestFilter,
    remove: fn(Range<usize>, String) -> A,
    clear: A,
    on_action: &ActionHandler<A>,
) -> Div {
    let chips = filter.parsed.chips();
    let row = h_flex().flex_wrap().items_center().gap(px(theme::PR_QUERY_HINT_GAP_PX));
    if chips.is_empty() {
        return row.child(
            div()
                .debug_selector(|| REPO_PR_QUERY_NO_FILTERS_SELECTOR.to_owned())
                .child(muted_text(copy::PR_QUERY_NO_FILTERS)),
        );
    }
    row.children(chips.iter().enumerate().map(|(index, chip)| {
        filter_chip(
            repo_pr_query_chip_id(index),
            &chip.label,
            ChipFlags { negated: chip.negated, invalid: chip.invalid },
            action_click(on_action, remove(chip.span.clone(), chip.original.clone())),
        )
    }))
    .child(text_action(
        REPO_PR_QUERY_CLEAR_ID,
        copy::PR_QUERY_CLEAR_ALL,
        press(action_click(on_action, clear)),
    ))
}

pub struct QueryBoxActions<A> {
    pub pick: fn(String) -> A,
    pub dismiss: A,
    pub replace: fn(Range<usize>, String, String) -> A,
    pub remove: fn(Range<usize>, String) -> A,
    pub clear: A,
}

pub fn pr_query_box<A: Clone + 'static>(
    search: Div,
    model: &RepositoryPullRequestsModel,
    actions: QueryBoxActions<A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let QueryBoxActions { pick, dismiss, replace, remove, clear } = actions;
    let highlighted = model.highlighted_suggestion();
    let panel = model.suggestions_open().then(|| {
        v_flex()
            .children(model.suggestions().iter().enumerate().map(|(index, suggestion)| {
                suggestion_row(index, suggestion, highlighted == Some(index), pick, on_action)
            }))
            .into_any_element()
    });
    let handler = Rc::clone(on_action);
    let filter = model.filter();
    let hint = filter.parsed.hint(&filter.query);
    let host = dropdown_host(
        REPO_PR_QUERY_SUGGESTIONS_ID,
        search,
        panel,
        theme::PR_QUERY_SUGGESTIONS_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| handler(dismiss.clone(), cx),
    );
    v_flex()
        .gap(px(theme::PR_QUERY_HINT_GAP_PX))
        .child(host)
        .child(chip_row(filter, remove, clear, on_action))
        .children(hint.map(|hint| query_hint(&hint, replace, on_action)))
}
