use gitvane_core::vm_sign_in::takes_pasted_code;
use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, div, px};

use super::modal_overlay::modal_frame_sized;
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, dialog_actions, dialog_panel, edit_action,
    muted_text, press, press_if, progress_bar_indeterminate, scroll_column, section_title,
    text_input,
};
use crate::copy;
use crate::element_ids;
use crate::model::{SignInAction, SignInPhase, SignInView};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    DeviceCodeActions, DeviceCodeIds, FocusTrap, device_code_panel, radio_row, window_layer,
};
use crate::theme;

pub fn sign_in_dialog(
    view: &SignInView<'_>,
    focus: &FocusHandle,
    on_action: &ActionHandler<SignInAction>,
) -> AnyElement {
    let phase = view.phase;
    let pastes = takes_pasted_code(view.tool);
    let line = match phase {
        SignInPhase::Waiting if !pastes => copy::SIGN_IN_DEVICE_WAITING.to_owned(),
        SignInPhase::Waiting => copy::sign_in_minutes_left(view.minutes_left),
        SignInPhase::Choosing => copy::SIGN_IN_CHOOSE_PLAN.to_owned(),
        SignInPhase::Checking => copy::SIGN_IN_CHECKING.to_owned(),
        SignInPhase::Ended => copy::SIGN_IN_ENDED.to_owned(),
    };
    let body = if phase == SignInPhase::Choosing {
        plan_list(view, on_action)
    } else if !pastes {
        device_code(view, on_action)
    } else {
        code_entry(view, on_action)
    };
    let submit = if phase == SignInPhase::Ended {
        button(
            ButtonKind::Primary,
            element_ids::SIGN_IN_RESTART_ID,
            copy::SIGN_IN_RESTART,
            press(action_click(on_action, SignInAction::Restart)),
        )
    } else if !pastes {
        button(
            ButtonKind::Primary,
            element_ids::SIGN_IN_COPY_ID,
            copy::ACCOUNT_SIGN_IN_COPY_CODE,
            press_if(view.device_code.is_some(), action_click(on_action, SignInAction::CopyCode)),
        )
    } else {
        let ready = match phase {
            SignInPhase::Waiting => !view.code.trim().is_empty(),
            SignInPhase::Choosing => view.picked.is_some(),
            SignInPhase::Checking | SignInPhase::Ended => false,
        };
        button(
            ButtonKind::Primary,
            element_ids::SIGN_IN_SEND_ID,
            copy::SIGN_IN_SEND,
            press_if(ready, action_click(on_action, SignInAction::Send)),
        )
    };
    let panel = dialog_panel(theme::palette().border)
        .debug_selector(|| element_ids::SIGN_IN_DIALOG_ID.to_owned())
        .w(px(theme::FORM_DIALOG_WIDTH_PX))
        .child(section_title(copy::sign_in_title(view.tool)))
        .child(muted_text(copy::sign_in_sentence(view.tool)))
        .child(div().h(px(theme::SIGN_IN_BODY_HEIGHT_PX)).overflow_hidden().child(body))
        .child(
            div()
                .h(px(theme::PROGRESS_TRACK_HEIGHT_PX))
                .children((phase == SignInPhase::Checking).then(progress_bar_indeterminate)),
        )
        .child(muted_text(line).h(px(theme::SIGN_IN_LINE_HEIGHT_PX)).truncate())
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

fn code_entry(view: &SignInView<'_>, on_action: &ActionHandler<SignInAction>) -> AnyElement {
    let waiting = view.phase == SignInPhase::Waiting;
    let shown =
        if view.phase == SignInPhase::Checking { copy::SIGN_IN_HIDDEN_CODE } else { view.code };
    layout::column(layout::NORMAL)
        .child(
            text_input(
                element_ids::SIGN_IN_CODE_ID,
                shown,
                copy::sign_in_code_field(view.tool),
                edit_action(on_action, |code| SignInAction::Edit(code.into())),
            )
            .autofocus(true)
            .readonly(!waiting)
            .on_enter_action(on_action, SignInAction::Send),
        )
        .child(button(
            ButtonKind::Secondary,
            element_ids::SIGN_IN_REOPEN_ID,
            copy::SIGN_IN_REOPEN,
            press_if(waiting, action_click(on_action, SignInAction::Reopen)),
        ))
        .into_any_element()
}

fn device_code(view: &SignInView<'_>, on_action: &ActionHandler<SignInAction>) -> AnyElement {
    let Some(code) = view.device_code else {
        return muted_text(copy::SIGN_IN_DEVICE_PENDING).into_any_element();
    };
    let ids = DeviceCodeIds {
        code_selector: element_ids::SIGN_IN_DEVICE_CODE_SELECTOR,
        open: element_ids::SIGN_IN_REOPEN_ID,
        copy: element_ids::SIGN_IN_COPY_ID,
        cancel: element_ids::SIGN_IN_DEVICE_CANCEL_ID,
    };
    let waiting = view.phase == SignInPhase::Waiting;
    let open = press_if(waiting, action_click(on_action, SignInAction::Reopen));
    let actions = DeviceCodeActions { open, copy: None, cancel: None };
    device_code_panel(&ids, Some(code), None, actions).into_any_element()
}

fn plan_list(view: &SignInView<'_>, on_action: &ActionHandler<SignInAction>) -> AnyElement {
    scroll_column(element_ids::SIGN_IN_PLANS_ID)
        .h_full()
        .children(view.plans.iter().enumerate().map(|(index, name)| {
            radio_row(
                format!("{}{index}", element_ids::SIGN_IN_PLAN_ID_PREFIX).into(),
                copy::sign_in_plan(index + 1, name),
                None,
                view.picked == Some(index),
                Box::new(action_click(on_action, SignInAction::Pick(index))),
            )
        }))
        .into_any_element()
}
