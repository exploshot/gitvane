use gpui::prelude::*;
use gpui::{Div, SharedString, px};

use super::{DropdownAlign, SelectState, labeled_input, select_control};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::theme;

pub fn branch_select<A: Clone + 'static>(
    (selector, label): (&'static str, Option<&'static str>),
    (chosen, unchosen): (Option<&str>, Option<&'static str>),
    branches: &[impl AsRef<str>],
    state: SelectState,
    (set_open, pick): (impl Fn(bool) -> A, impl Fn(String) -> A),
    on_action: &ActionHandler<A>,
) -> Div {
    let chosen = chosen.filter(|chosen| !chosen.is_empty());
    let value = match (chosen.or(unchosen), branches.is_empty()) {
        (Some(value), _) => value,
        (None, false) => copy::BRANCH_SELECT_PLACEHOLDER,
        (None, true) => copy::BRANCH_SELECT_EMPTY,
    };
    let state = SelectState { enabled: state.enabled && !branches.is_empty(), ..state };
    let choices = branches
        .iter()
        .map(|branch| branch.as_ref().to_owned())
        .map(|branch| (SharedString::from(branch.clone()), pick(branch)))
        .collect();
    let value = value.to_owned();
    let align = DropdownAlign::Start;
    let control = select_control(selector, value, state, set_open, choices, align, on_action);
    let field = match label {
        Some(label) => labeled_input(label, control.w(px(theme::SETTINGS_CONTROL_WIDTH_PX))),
        None => control,
    };
    field.debug_selector(move || selector.to_owned())
}
