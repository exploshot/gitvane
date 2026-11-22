use gpui::{AnimationExt, AnyElement, ElementId, IntoElement, SpringAnimation, SpringConfig};

use crate::theme;

pub fn reveal_spring<E: IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    revealed: bool,
    apply: impl FnOnce(E, f32) -> E + 'static,
) -> AnyElement {
    let target = if revealed { 1.0_f32 } else { 0.0 };
    let config = SpringConfig::new(
        theme::REVEAL_SPRING_STIFFNESS,
        theme::REVEAL_SPRING_DAMPING,
        theme::REVEAL_SPRING_MASS,
    );
    element.with_spring(id, SpringAnimation::new(config).to(target), apply).into_any_element()
}
