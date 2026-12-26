use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div};

use crate::atoms::{ButtonKind, IconButtonKind, IconName, button, icon_button, press_if};
use crate::copy;
use crate::element_ids::{COMPARE_CLOSE_ID, COMPARE_FORM_SELECTOR, COMPARE_LOAD_ID};
use crate::model::CompareForm;

pub type CompareRun = Rc<dyn Fn(&mut App)>;

pub fn compare_form_panel(
    old: Div,
    new: Div,
    path: Div,
    model: &CompareForm,
    run: &CompareRun,
    close: &CompareRun,
) -> Div {
    let run = Rc::clone(run);
    let close = Rc::clone(close);
    layout::column(layout::NORMAL)
        .debug_selector(|| COMPARE_FORM_SELECTOR.to_owned())
        .flex_none()
        .p_3()
        .child(old)
        .child(new)
        .child(path)
        .child(
            layout::inline(layout::NORMAL)
                .justify_end()
                .child(button(
                    ButtonKind::Secondary,
                    COMPARE_LOAD_ID,
                    copy::COMPARE_LOAD,
                    press_if(model.request().is_some(), move |_, _, cx| run(cx)),
                ))
                .child(icon_button(
                    COMPARE_CLOSE_ID,
                    IconName::X,
                    copy::COMPARE_CLOSE,
                    IconButtonKind::Compact,
                    press_if(true, move |_, _, cx| close(cx)),
                )),
        )
}
