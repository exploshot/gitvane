use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, muted_text, press_if, stepper};
use crate::copy;
use crate::model::{FlowAction, FlowStepper, StepperState};
use crate::theme::ThemeStyle;

pub fn flow_stepper_row(
    label: impl Into<SharedString>,
    key: &'static str,
    stepper_kind: FlowStepper,
    state: StepperState,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let adjust = |increase: bool| {
        let handler = on_action.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            handler(FlowAction::Adjust { stepper: stepper_kind, increase }, cx)
        }
    };
    let value = match state.value {
        Some(value) => SharedString::from(value.to_string()),
        None => SharedString::from(copy::FLOW_STEPPER_UNSET),
    };
    layout::inline(layout::NORMAL).justify_between().type_primary().child(muted_text(label)).child(
        stepper(
            key,
            div().child(value),
            None,
            (
                press_if(state.can_decrease, adjust(false)),
                press_if(state.can_increase, adjust(true)),
            ),
        ),
    )
}
