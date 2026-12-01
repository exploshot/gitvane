use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString};
use gpui_base::v_flex;

use super::menu_row::{menu_highlight, rich_menu_row};
use super::popover::{DropdownAlign, dropdown_host};
use crate::atoms::{ActionHandler, action_click, avatar, status_dot};
use crate::element_ids::{REPO_PR_QUERY_SUGGESTIONS_ID, repo_pr_query_suggestion_id};
use crate::model::{Adornment, CiBucket, QuerySuggestions, Suggestion};
use crate::theme;

pub struct QuerySuggestionsView<'a> {
    pub suggestions: &'a QuerySuggestions,
    pub open: bool,
    pub highlighted: Option<usize>,
}

fn ci_colour(bucket: CiBucket) -> u32 {
    let palette = theme::palette();
    match bucket {
        CiBucket::Success => palette.success,
        CiBucket::Failure => palette.danger,
        CiBucket::Pending => palette.warning,
    }
}

fn adornment_element(adornment: &Adornment) -> AnyElement {
    match adornment {
        Adornment::Initial(initial) => {
            avatar(initial.to_string(), theme::PR_QUERY_SUGGESTION_AVATAR_PX).into_any_element()
        }
        Adornment::Ci(bucket) => status_dot(ci_colour(*bucket)).into_any_element(),
    }
}

fn suggestion_row<A: Clone + 'static>(
    index: usize,
    suggestion: &Suggestion,
    highlighted: bool,
    pick: fn(usize) -> A,
    on_action: &ActionHandler<A>,
) -> impl IntoElement {
    menu_highlight(
        rich_menu_row(
            repo_pr_query_suggestion_id(index),
            suggestion.adornment.as_ref().map(adornment_element),
            suggestion.label.clone(),
            suggestion.description.map(SharedString::from),
            suggestion.count.map(|count| SharedString::from(count.to_string())),
            action_click(on_action, pick(index)),
        ),
        highlighted,
    )
}

pub fn pr_query_box<A: Clone + 'static>(
    search: Div,
    view: &QuerySuggestionsView,
    pick: fn(usize) -> A,
    dismiss: A,
    on_action: &ActionHandler<A>,
) -> Div {
    let panel = view.open.then(|| {
        v_flex()
            .children(view.suggestions.items().iter().enumerate().map(|(index, suggestion)| {
                suggestion_row(index, suggestion, view.highlighted == Some(index), pick, on_action)
            }))
            .into_any_element()
    });
    let handler = Rc::clone(on_action);
    dropdown_host(
        REPO_PR_QUERY_SUGGESTIONS_ID,
        search,
        panel,
        theme::PR_QUERY_SUGGESTIONS_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| handler(dismiss.clone(), cx),
    )
}
