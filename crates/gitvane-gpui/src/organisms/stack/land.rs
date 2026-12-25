use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, FocusHandle, Window, div};

use super::StackHandler;
use crate::atoms::{
    ButtonKind, action_click, action_press, button, meta_text, muted_text, secondary_button,
};
use crate::copy;
use crate::element_ids::{STACK_LAND_CANCEL_ID, STACK_LAND_CONFIRM_ID, STACK_LAND_DIALOG_SELECTOR};
use crate::model::{StackAction, StackLandDialog};
use crate::organisms::modal_overlay::{FormDialog, form_dialog};

#[derive(IntoElement)]
pub struct LandDialogHost {
    pub dialog: Option<StackLandDialog>,
    pub on_action: StackHandler,
}

struct DialogFocus {
    handle: FocusHandle,
    previous: Option<FocusHandle>,
    open: bool,
}

impl RenderOnce for LandDialogHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            ElementId::Name(STACK_LAND_DIALOG_SELECTOR.into()),
            cx,
            |_, cx| DialogFocus { handle: cx.focus_handle(), previous: None, open: false },
        );
        let shown = self.dialog.is_some();
        let handle = state.update(cx, |focus, cx| {
            match (shown, focus.open) {
                (true, false) => {
                    focus.previous = window.focused(cx);
                    window.focus(&focus.handle, cx);
                    focus.open = true;
                }
                (false, true) => {
                    focus.open = false;
                    match focus.previous.take() {
                        Some(previous) => window.focus(&previous, cx),
                        None => window.blur(cx),
                    }
                }
                (true, true) | (false, false) => {}
            }
            focus.handle.clone()
        });
        div()
            .absolute()
            .children(self.dialog.map(|dialog| land_dialog(&dialog, &handle, &self.on_action)))
    }
}

fn land_dialog(
    dialog: &StackLandDialog,
    focus: &FocusHandle,
    on_action: &StackHandler,
) -> AnyElement {
    let body = layout::column(layout::COMPACT)
        .child(dialog.subject.clone())
        .child(muted_text(copy::stack_land_target(&dialog.trunk)))
        .child(muted_text(dialog.note))
        .children(dialog.writes.iter().map(|write| {
            layout::inline(layout::NORMAL)
                .child(div().flex_none().child(meta_text(write.pull_request.clone())))
                .child(layout::flexible().truncate().child(write.branch.clone()))
                .child(div().flex_none().child(meta_text(write.detail.clone())))
        }))
        .children(dialog.writes.is_empty().then(|| muted_text(copy::STACK_LAND_NO_WRITES)))
        .children(dialog.stop.as_deref().map(|stop| muted_text(copy::stack_land_stop(stop))));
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
