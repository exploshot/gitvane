use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, Stateful, div};
use gpui_base::v_flex;

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, press};
use crate::copy;
use crate::element_ids::{REVIEW_OPEN_RUN_ID, review_run_id};
use crate::model::{ReviewRuns, ReviewRunsIntent};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row};
use crate::theme;

fn trigger(on_intent: &ActionHandler<ReviewRunsIntent>, intent: ReviewRunsIntent) -> Stateful<Div> {
    button(
        ButtonKind::Secondary,
        REVIEW_OPEN_RUN_ID,
        copy::REVIEW_OPEN_RUN,
        press(action_click(on_intent, intent)),
    )
}

pub fn open_run_control(
    runs: &ReviewRuns,
    on_intent: &ActionHandler<ReviewRunsIntent>,
) -> Option<Div> {
    match runs.entries() {
        [] => None,
        [only] => {
            Some(div().flex_none().child(trigger(on_intent, ReviewRunsIntent::Open(only.run_id))))
        }
        entries => {
            let panel = runs.is_open().then(|| {
                v_flex()
                    .children(entries.iter().enumerate().map(|(index, entry)| {
                        menu_row(
                            review_run_id(index),
                            entry.label.clone(),
                            false,
                            press(action_click(on_intent, ReviewRunsIntent::Open(entry.run_id))),
                        )
                    }))
                    .into_any_element()
            });
            let dismiss = Rc::clone(on_intent);
            Some(dropdown_host(
                REVIEW_OPEN_RUN_ID,
                trigger(on_intent, ReviewRunsIntent::Toggle(!runs.is_open())),
                panel,
                theme::CONTEXT_MENU_WIDTH_PX,
                DropdownAlign::Start,
                move |_, _, cx| dismiss(ReviewRunsIntent::Toggle(false), cx),
            ))
        }
    }
}
