use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, muted_text, stepper};
use crate::model::{FlowAction, FlowStepper, StepperState};

pub fn flow_stepper_row(
    label: &'static str,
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
    div().flex().items_center().justify_between().gap_2().text_sm().child(muted_text(label)).child(
        stepper(
            key,
            div().child(SharedString::from(state.value.to_string())),
            state.can_decrease,
            state.can_increase,
            adjust(false),
            adjust(true),
        ),
    )
}
