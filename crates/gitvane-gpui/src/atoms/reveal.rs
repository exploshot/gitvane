use std::time::Duration;

use gpui::{Animation, AnimationExt, AnyElement, ElementId, IntoElement};

use crate::theme;

const IN_ANIMATION: &str = "reveal-in";
const OUT_ANIMATION: &str = "reveal-out";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RevealPhase {
    #[default]
    Hidden,
    In,
    Out,
    Shown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealSide {
    Stats,
    Action,
}

impl RevealPhase {
    fn revealed(self, progress: f32) -> f32 {
        match self {
            Self::Hidden => 0.0,
            Self::In => progress,
            Self::Out => 1.0 - progress,
            Self::Shown => 1.0,
        }
    }

    fn animation_name(self) -> &'static str {
        if self == Self::Out { OUT_ANIMATION } else { IN_ANIMATION }
    }
}

pub fn crossfade<E: IntoElement + 'static>(
    element: E,
    id: ElementId,
    phase: RevealPhase,
    side: RevealSide,
    apply: impl Fn(E, f32) -> E + 'static,
) -> AnyElement {
    let opacity = move |progress: f32| {
        let revealed = phase.revealed(progress);
        if side == RevealSide::Action { revealed } else { 1.0 - revealed }
    };
    match phase {
        RevealPhase::In | RevealPhase::Out => element
            .with_animation(
                ElementId::from((id, phase.animation_name())),
                Animation::new(Duration::from_millis(theme::WORKING_ACTION_REVEAL_MS)),
                move |element, progress| apply(element, opacity(progress)),
            )
            .into_any_element(),
        RevealPhase::Hidden | RevealPhase::Shown => apply(element, opacity(1.0)).into_any_element(),
    }
}
