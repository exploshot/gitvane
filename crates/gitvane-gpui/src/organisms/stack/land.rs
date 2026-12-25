use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, div};

use super::StackHandler;
use crate::atoms::{
    ButtonKind, action_click, action_press, button, meta_text, muted_text, secondary_button,
};
use crate::copy;
use crate::element_ids::{STACK_LAND_CANCEL_ID, STACK_LAND_CONFIRM_ID, STACK_LAND_DIALOG_SELECTOR};
use crate::model::{StackAction, StackLandDialog};
use crate::organisms::modal_overlay::{FormDialog, form_dialog};

pub fn land_dialog(
    dialog: &StackLandDialog,
    focus: &FocusHandle,
    on_action: &StackHandler,
) -> AnyElement {
    let body = layout::column(layout::COMPACT)
        .child(muted_text(copy::stack_land_target(&dialog.trunk)))
        .child(muted_text(dialog.note))
        .children(dialog.layers.iter().map(|layer| {
            layout::inline(layout::NORMAL)
                .child(div().flex_none().child(meta_text(layer.pull_request.clone())))
                .child(layout::flexible().truncate().child(layer.branch.clone()))
                .child(div().flex_none().child(meta_text(layer.detail.clone())))
        }));
    form_dialog(
        FormDialog {
            selector: STACK_LAND_DIALOG_SELECTOR,
            title: copy::STACK_LAND_TITLE,
            body,
            cancel: secondary_button(
                STACK_LAND_CANCEL_ID,
                copy::CANCEL,
                action_click(on_action, StackAction::CancelLand),
            ),
            submit: button(
                ButtonKind::Primary,
                STACK_LAND_CONFIRM_ID,
                copy::STACK_ACTION_CONFIRM_LAND,
                action_press(on_action, StackAction::ConfirmLand),
            ),
        },
        focus,
        on_action,
        StackAction::CancelLand,
    )
}
