use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, Stateful, div};
use gpui_base::v_flex;

use crate::atoms::{ActionHandler, action_click, action_press, secondary_button};
use crate::copy;
use crate::element_ids::{REVIEW_OPEN_RUN_ID, review_run_id};
use crate::model::{ReviewRuns, ReviewRunsIntent};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row, open_on_arrows};
use crate::theme;

fn trigger(on_intent: &ActionHandler<ReviewRunsIntent>, intent: ReviewRunsIntent) -> Stateful<Div> {
    secondary_button(REVIEW_OPEN_RUN_ID, copy::REVIEW_OPEN_RUN, action_click(on_intent, intent))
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
                            action_press(on_intent, ReviewRunsIntent::Open(entry.run_id)),
                        )
                    }))
                    .into_any_element()
            });
            let dismiss = Rc::clone(on_intent);
            Some(dropdown_host(
                REVIEW_OPEN_RUN_ID,
                open_on_arrows(
                    trigger(on_intent, ReviewRunsIntent::Toggle(!runs.is_open())),
                    runs.is_open(),
                    action_click(on_intent, ReviewRunsIntent::Toggle(true)),
                ),
                panel,
                theme::CONTEXT_MENU_WIDTH_PX,
                DropdownAlign::Start,
                move |_, _, cx| dismiss(ReviewRunsIntent::Toggle(false), cx),
            ))
        }
    }
}
