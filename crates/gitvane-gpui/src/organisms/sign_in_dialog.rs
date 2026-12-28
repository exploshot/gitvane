use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, px};

use super::modal_overlay::modal_frame_sized;
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, dialog_actions, dialog_panel, edit_action,
    muted_text, press, press_if, progress_bar_indeterminate, section_title, text_input,
};
use crate::copy;
use crate::element_ids;
use crate::model::{SignInAction, SignInPhase, SignInView};
use crate::molecules::content_layout as layout;
use crate::molecules::{FocusTrap, window_layer};
use crate::theme;

pub fn sign_in_dialog(
    view: &SignInView<'_>,
    focus: &FocusHandle,
    on_action: &ActionHandler<SignInAction>,
) -> AnyElement {
    let ended = view.phase == SignInPhase::Ended;
    let line = match view.phase {
        SignInPhase::Waiting => copy::sign_in_minutes_left(view.minutes_left),
        SignInPhase::Checking => copy::SIGN_IN_CHECKING.to_owned(),
        SignInPhase::Ended => copy::SIGN_IN_ENDED.to_owned(),
    };
    let code = (view.phase == SignInPhase::Waiting).then(|| {
        layout::column(layout::NORMAL)
            .child(
                text_input(
                    element_ids::SIGN_IN_CODE_ID,
                    view.code,
                    copy::MODEL_ANTIGRAVITY_CODE,
                    edit_action(on_action, |code| SignInAction::Edit(code.into())),
                )
                .autofocus(true)
                .on_enter_action(on_action, SignInAction::Send),
            )
            .child(button(
                ButtonKind::Secondary,
                element_ids::SIGN_IN_REOPEN_ID,
                copy::SIGN_IN_REOPEN,
                press(action_click(on_action, SignInAction::Reopen)),
            ))
    });
    let submit = if ended {
        button(
            ButtonKind::Primary,
            element_ids::SIGN_IN_RESTART_ID,
            copy::SIGN_IN_RESTART,
            press(action_click(on_action, SignInAction::Restart)),
        )
    } else {
        button(
            ButtonKind::Primary,
            element_ids::SIGN_IN_SEND_ID,
            copy::SIGN_IN_SEND,
            press_if(!view.code.trim().is_empty(), action_click(on_action, SignInAction::Send)),
        )
    };
    let panel = dialog_panel(theme::palette().border)
        .debug_selector(|| element_ids::SIGN_IN_DIALOG_ID.to_owned())
        .w(px(theme::FORM_DIALOG_WIDTH_PX))
        .child(section_title(copy::SIGN_IN_TITLE))
        .child(muted_text(copy::SIGN_IN_SENTENCE))
        .children(code)
        .children((view.phase == SignInPhase::Checking).then(progress_bar_indeterminate))
        .child(muted_text(line))
        .child(dialog_actions(
            button(
                ButtonKind::Secondary,
                element_ids::SIGN_IN_CANCEL_ID,
                copy::CANCEL,
                press(action_click(on_action, SignInAction::Close)),
            ),
            submit,
        ));
    let escape = std::rc::Rc::clone(on_action);
    window_layer(
        modal_frame_sized(layout::column(layout::NORMAL).child(panel), theme::FORM_DIALOG_WIDTH_PX)
            .trap_focus(focus)
            .on_escape(move |_, _, cx| escape(SignInAction::Close, cx)),
        theme::MODAL_SHELL_PRIORITY,
    )
}
