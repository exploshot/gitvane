use gpui::{Div, div, prelude::*, px};

use shared_types::{FitSuggested, FitSuggestion, FitVerdict, StoredFitSuggestions};

use crate::atoms::{ActionHandler, action_press, muted_text, scroll_column, text_action};
use crate::copy;
use crate::element_ids::{
    LOCAL_FIT_ASK_ID, LOCAL_FIT_CONFIRM_ID, LOCAL_FIT_FIRST_ID, LOCAL_FIT_REMOVE_ID,
    LOCAL_FIT_SECOND_ID, LOCAL_FIT_SUGGESTIONS_ID,
};
use crate::theme;

#[derive(Debug, Clone, Copy)]
pub enum FitAction {
    Close,
    Ask,
    Allow,
    NotNow,
    Open { index: usize, second: bool },
    Confirm(usize),
    Remove(usize),
}

pub struct FitHelp<'a> {
    pub offered: bool,
    pub asking: bool,
    pub answered: Option<&'a StoredFitSuggestions>,
}

fn suggestion_row(index: usize, found: &FitSuggested, on_action: &ActionHandler<FitAction>) -> Div {
    let FitSuggestion { from, to, agreement } = &found.suggestion;
    let confirmed = found.verdict == FitVerdict::Confirmed;
    let place = |path: &str, line: u32| copy::constellation_location(path, Some((line, line)));
    let text = copy::fit_suggestion(
        confirmed,
        &place(&from.path, from.line),
        &place(&to.path, to.line),
        agreement,
    );
    let button = |id: &'static str, label: ::texts::Text, action| {
        text_action((id, index), label, action_press(on_action, action))
    };
    let open = |second| FitAction::Open { index, second };
    div().flex().flex_col().child(muted_text(text)).child(
        div()
            .flex()
            .gap_2()
            .child(button(LOCAL_FIT_FIRST_ID, copy::FIT_OPEN_FIRST, open(false)))
            .child(button(LOCAL_FIT_SECOND_ID, copy::FIT_OPEN_SECOND, open(true)))
            .children((!confirmed).then(|| {
                button(LOCAL_FIT_CONFIRM_ID, copy::COMMON_CONFIRM, FitAction::Confirm(index))
            }))
            .child(button(LOCAL_FIT_REMOVE_ID, copy::COMMON_REMOVE, FitAction::Remove(index))),
    )
}

fn suggestions(found: &StoredFitSuggestions, on_action: &ActionHandler<FitAction>) -> Div {
    let kept = found
        .found
        .iter()
        .enumerate()
        .filter(|(_, one)| one.verdict != FitVerdict::Removed)
        .map(|(index, one)| suggestion_row(index, one, on_action))
        .collect::<Vec<_>>();
    let dropped = found.dropped;
    let column = scroll_column(LOCAL_FIT_SUGGESTIONS_ID)
        .gap_2()
        .p_3()
        .children(kept.is_empty().then(|| muted_text(copy::FIT_NONE_SUGGESTED)))
        .children(kept)
        .children((dropped > 0).then(|| muted_text(copy::fit_dropped(dropped))));
    div().flex().flex_col().h(px(theme::FIT_SUGGESTIONS_HEIGHT_PX)).child(column)
}

pub fn fit_help(help: &FitHelp<'_>, on_action: &ActionHandler<FitAction>) -> Div {
    let ask = help.offered.then(|| {
        let label = if help.asking { copy::FIT_ASKING } else { copy::FIT_ASK };
        let click = (!help.asking).then(|| action_press(on_action, FitAction::Ask)).flatten();
        div().p_3().child(text_action(LOCAL_FIT_ASK_ID, label, click))
    });
    div()
        .flex()
        .flex_col()
        .children(help.answered.map(|found| suggestions(found, on_action)))
        .children(ask)
}
