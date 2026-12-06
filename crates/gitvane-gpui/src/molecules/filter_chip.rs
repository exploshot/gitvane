use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Stateful, Window};

use crate::atoms::{ButtonKind, button, press};
use crate::copy;

pub fn filter_chip(
    id: impl Into<ElementId>,
    label: &str,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(ButtonKind::Secondary, id, copy::pr_filter_chip(label), press(on_remove))
}
