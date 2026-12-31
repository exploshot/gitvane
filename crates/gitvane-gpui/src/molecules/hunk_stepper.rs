use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString};
use texts::Caption;

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button, muted_text};

pub struct HunkStep {
    pub id: &'static str,
    pub label: Caption,
}

pub struct HunkStepper {
    pub previous: HunkStep,
    pub next: HunkStep,
    pub position: SharedString,
}

pub fn hunk_stepper(
    props: HunkStepper,
    (on_previous, on_next): (Option<ClickHandler>, Option<ClickHandler>),
) -> Div {
    layout::inline(layout::COMPACT)
        .child(icon_button(
            props.previous.id,
            IconName::ChevronUp,
            props.previous.label,
            IconButtonKind::Compact,
            on_previous,
        ))
        .child(icon_button(
            props.next.id,
            IconName::ChevronDown,
            props.next.label,
            IconButtonKind::Compact,
            on_next,
        ))
        .child(muted_text(props.position))
}
