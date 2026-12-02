use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div};

use crate::atoms::{IconButtonKind, IconName, icon_button, muted_text, press_if};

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
        .gap_1()
        .child(icon_button(
            props.previous.id,
            IconName::ChevronUp,
            props.previous.label,
            IconButtonKind::Compact,
            press_if(props.previous.enabled, on_previous),
        ))
        .child(icon_button(
            props.next.id,
            IconName::ChevronDown,
            props.next.label,
            IconButtonKind::Compact,
            press_if(props.next.enabled, on_next),
        ))
        .child(muted_text(props.position))
}
