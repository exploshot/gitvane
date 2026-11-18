use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div};

use crate::atoms::{muted_text, text_action};

pub struct HunkStep {
    pub id: &'static str,
    pub label: &'static str,
    pub enabled: bool,
}

pub struct HunkStepper {
    pub previous: HunkStep,
    pub next: HunkStep,
    pub position: SharedString,
}

pub fn hunk_stepper(
    props: HunkStepper,
    on_previous: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(text_action(
            props.previous.id,
            props.previous.label,
            props.previous.enabled,
            on_previous,
        ))
        .child(text_action(props.next.id, props.next.label, props.next.enabled, on_next))
        .child(muted_text(props.position))
}
