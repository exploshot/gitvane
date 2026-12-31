use gpui::prelude::*;
use gpui::{Div, SharedString};
use texts::Caption;

use super::{DropdownAlign, SelectState, labeled_input, select_control};
use crate::atoms::ActionHandler;
use crate::copy;

pub fn branch_select<A: Clone + 'static>(
    (selector, label): (&'static str, Option<Caption>),
    (chosen, unchosen): (Option<&str>, Option<Caption>),
    branches: &[impl AsRef<str>],
    state: SelectState,
    (set_open, pick): (impl Fn(bool) -> A, impl Fn(String) -> A),
    on_action: &ActionHandler<A>,
) -> Div {
    let chosen = chosen.filter(|chosen| !chosen.is_empty());
    let chosen = chosen.map(|chosen| SharedString::from(chosen.to_owned()));
    let value = match (chosen.or_else(|| unchosen.map(Into::into)), branches.is_empty()) {
        (Some(value), _) => value,
        (None, false) => copy::BRANCH_SELECT_PLACEHOLDER.into(),
        (None, true) => copy::BRANCH_SELECT_EMPTY.into(),
    };
    let state = SelectState { enabled: state.enabled && !branches.is_empty(), ..state };
    let choices = branches
        .iter()
        .map(|branch| branch.as_ref().to_owned())
        .map(|branch| (SharedString::from(branch.clone()), pick(branch)))
        .collect();
    let align = DropdownAlign::Start;
    let control = select_control(selector, value, state, set_open, choices, align, on_action);
    let field = match label {
        Some(label) => labeled_input(label, control.w_full()),
        None => control,
    };
    field.debug_selector(move || selector.to_owned())
}
