use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, px};
use gpui_base::v_flex;

use super::popover::{DropdownAlign, dropdown_host};
use super::query_hint::query_hint;
use super::switcher::{SwitcherChoice, choice_row};
use crate::atoms::{ActionHandler, action_click, avatar, color_swatch, status_dot};
use crate::element_ids::{REPO_PR_QUERY_SUGGESTIONS_ID, repo_pr_query_suggestion_id};
use crate::model::{Adornment, RepositoryPullRequestsModel, Suggestion};
use crate::theme;

fn adornment_element(adornment: &Adornment) -> AnyElement {
    match adornment {
        Adornment::Initials(initials) => {
            avatar(initials.clone(), theme::PR_QUERY_SUGGESTION_AVATAR_PX).into_any_element()
        }
        Adornment::Ci(tone) => status_dot(tone.color()).into_any_element(),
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

pub fn pr_query_box<A: Clone + 'static>(
    search: Div,
    model: &RepositoryPullRequestsModel,
    pick: fn(String) -> A,
    dismiss: A,
    replace: fn(Range<usize>, String, String) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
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
        .children(hint.map(|hint| query_hint(&hint, replace, on_action)))
}
