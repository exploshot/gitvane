use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{Div, SharedString};
use gpui_base::v_flex;

use super::{DropdownAlign, SwitcherChoice, choice_row, dropdown_host};
use crate::atoms::{ActionHandler, action_click, edit_action, text_input};
use crate::theme;

pub struct PickerField<'a> {
    pub id: &'static str,
    pub suggestions_id: &'static str,
    pub suggestion_id: fn(usize) -> SharedString,
    pub draft: &'a str,
    pub placeholder: Caption,
}

pub struct PickerChoice<A> {
    pub name: String,
    pub detail: Option<String>,
    pub pick: A,
}

pub fn picker_input<A: Clone + 'static>(
    field: PickerField<'_>,
    choices: Vec<PickerChoice<A>>,
    edit: impl Fn(String) -> A + 'static,
    enter: A,
    dismiss: A,
    on_action: &ActionHandler<A>,
) -> Div {
    let input = text_input(field.id, field.draft, field.placeholder, edit_action(on_action, edit))
        .on_enter_action(on_action, enter);
    let panel = (!choices.is_empty()).then(|| {
        v_flex()
            .children(choices.into_iter().enumerate().map(|(index, choice)| {
                let name = SharedString::from(choice.name);
                choice_row(SwitcherChoice {
                    id: (field.suggestion_id)(index),
                    leading: None,
                    title: name.clone(),
                    tooltip: name,
                    detail: choice.detail.map(SharedString::from),
                    meta: None,
                    highlighted: false,
                    on_click: Box::new(action_click(on_action, choice.pick)),
                })
            }))
            .into_any_element()
    });
    let handler = Rc::clone(on_action);
    dropdown_host(
        field.suggestions_id,
        input,
        panel,
        theme::PR_REVIEWER_SUGGESTIONS_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| handler(dismiss.clone(), cx),
    )
}
