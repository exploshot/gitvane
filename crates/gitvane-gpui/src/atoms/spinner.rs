use std::time::Duration;

use gpui::prelude::*;
use gpui::{Animation, AnimationExt, AnyElement, ElementId, Transformation, percentage};

use crate::atoms::{IconName, IconSize, icon_sized};
use crate::theme;

const SPINNER_ANIMATION: &str = "spinner";

pub fn spinner(id: impl Into<ElementId>, size: IconSize, color: u32) -> AnyElement {
    let id: ElementId = id.into();
    icon_sized(IconName::LoaderCircle, size, color)
        .with_animation(
            (id, SPINNER_ANIMATION),
            Animation::new(Duration::from_millis(theme::SPINNER_PERIOD_MS)).repeat(),
            |spinner, progress| {
                spinner.with_transformation(Transformation::rotate(percentage(progress)))
            },
        )
        .into_any_element()
}
