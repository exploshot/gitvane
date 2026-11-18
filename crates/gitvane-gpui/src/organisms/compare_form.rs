use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Stateful, div, rgb};

use crate::atoms::{ButtonKind, button};
use crate::copy;
use crate::element_ids::{COMPARE_FORM_SELECTOR, COMPARE_LOAD_ID};
use crate::model::CompareForm;
use crate::theme;

pub type CompareRun = Rc<dyn Fn(&mut App)>;

pub fn compare_form_panel(
    old: Stateful<Div>,
    new: Stateful<Div>,
    model: &CompareForm,
    run: &CompareRun,
) -> Div {
    let run = Rc::clone(run);
    div()
        .debug_selector(|| COMPARE_FORM_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .p_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(div().flex_1().child(old))
        .child(div().flex_1().child(new))
        .child(button(
            ButtonKind::Secondary,
            COMPARE_LOAD_ID,
            copy::COMPARE_LOAD,
            model.request().is_some(),
            move |_, _, cx| run(cx),
        ))
}
