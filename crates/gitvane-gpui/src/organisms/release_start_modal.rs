use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, action_press_if, button, edit_action,
    info_hint, mono_text, muted_text, secondary_button, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    RELEASE_APPROVE_ID, RELEASE_BODY_ID, RELEASE_CANCEL_ID, RELEASE_DIALOG_SELECTOR,
    RELEASE_HINT_ID, RELEASE_PREVIEW_ID, RELEASE_STOP_BACK_ID, RELEASE_STOP_CONFIRM_ID,
    RELEASE_STOP_ID, RELEASE_STOP_PUT_BACK_ID, RELEASE_TAG_ID,
};
use crate::model::{
    FlowAction, FlowField, FlowLibraryModel, ReleaseStartAction, ReleaseStepRow, ReleaseStop,
};
use crate::molecules::labeled_input;
use crate::organisms::flow_windows::repository_choices;
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_shell};
use crate::theme;

fn step_card(row: &ReleaseStepRow) -> Div {
    v_flex()
        .gap_1()
        .child(section_title(row.title.clone()))
        .children(row.details.iter().cloned().map(muted_text))
}

pub fn release_start_modal(
    model: &FlowLibraryModel,
    focus: &FocusHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    let release = model.release();
    if !release.is_open() {
        return None;
    }
    if let Some(stop) = release.stopping() {
        return Some(release_window(
            focus,
            stop_body(stop),
            stop_footer(stop, release.is_loading(), on_action),
            on_action,
        ));
    }
    let tag = release.names_tag().then(|| {
        labeled_input(
            copy::RELEASE_TAG_LABEL,
            text_input(
                RELEASE_TAG_ID,
                release.tag(),
                copy::RELEASE_TAG_LABEL,
                edit_action(on_action, |text| FlowAction::Edit(FlowField::ReleaseTag, text)),
            )
            .on_focus_action(on_action, FlowAction::Focus(FlowField::ReleaseTag)),
        )
    });
    let body = v_flex()
        .gap_3()
        .p(px(theme::SPACE_16_PX))
        .children(release.names_tag().then(|| repository_choices(model, on_action)))
        .children(release.path().is_none().then(|| muted_text(copy::FLOW_RUN_NEEDS_REPOSITORY)))
        .children(tag)
        .children(release.steps().iter().map(step_card))
        .children(
            release.notices().into_iter().map(|notice| mono_text(notice, theme::palette().warning)),
        )
        .children(
            release.blocks().into_iter().map(|block| mono_text(block, theme::palette().danger)),
        );
    let preview = FlowAction::Release(ReleaseStartAction::Preview);
    let close = FlowAction::Release(ReleaseStartAction::Close);
    let footer = modal_bar()
        .child(secondary_button(
            RELEASE_PREVIEW_ID,
            copy::RELEASE_PREVIEW,
            action_click(on_action, preview),
        ))
        .children(release.can_stop().then(|| {
            secondary_button(
                RELEASE_STOP_ID,
                copy::RELEASE_STOP,
                action_click(on_action, FlowAction::Release(ReleaseStartAction::AskStop)),
            )
        }))
        .child(div().flex_1())
        .child(secondary_button(RELEASE_CANCEL_ID, copy::CANCEL, action_click(on_action, close)))
        .child(button(
            ButtonKind::Primary,
            RELEASE_APPROVE_ID,
            copy::RELEASE_APPROVE,
            action_press_if(
                release.can_approve(),
                on_action,
                FlowAction::Release(ReleaseStartAction::Approve),
            ),
        ));
    Some(release_window(focus, body, footer, on_action))
}

fn stop_body(stop: &ReleaseStop) -> Div {
    let done = if stop.done.is_empty() {
        vec![copy::RELEASE_STOP_NOTHING_DONE.to_owned()]
    } else {
        stop.done.clone()
    };
    v_flex()
        .gap_3()
        .p(px(theme::SPACE_16_PX))
        .child(section_title(copy::RELEASE_STOP_QUESTION))
        .child(step_card(&ReleaseStepRow {
            title: copy::RELEASE_STOP_DONE.to_owned(),
            details: done,
        }))
        .children((!stop.put_back.is_empty()).then(|| {
            step_card(&ReleaseStepRow {
                title: copy::RELEASE_STOP_LOCAL.to_owned(),
                details: stop.put_back.clone(),
            })
        }))
        .children(stop.pushed.then(|| muted_text(copy::RELEASE_STOP_PUSHED_STAYS)))
}

fn stop_footer(stop: &ReleaseStop, loading: bool, on_action: &ActionHandler<FlowAction>) -> Div {
    let confirm = |put_back| {
        action_press_if(
            !loading,
            on_action,
            FlowAction::Release(ReleaseStartAction::Stop { put_back }),
        )
    };
    modal_bar()
        .child(secondary_button(
            RELEASE_STOP_BACK_ID,
            copy::RELEASE_STOP_BACK,
            action_click(on_action, FlowAction::Release(ReleaseStartAction::KeepOpen)),
        ))
        .child(div().flex_1())
        .child(button(
            ButtonKind::Danger,
            RELEASE_STOP_CONFIRM_ID,
            copy::RELEASE_STOP,
            confirm(false),
        ))
        .children((!stop.put_back.is_empty()).then(|| {
            button(
                ButtonKind::Primary,
                RELEASE_STOP_PUT_BACK_ID,
                copy::RELEASE_STOP_PUT_BACK,
                confirm(true),
            )
        }))
}

fn release_window(
    focus: &FocusHandle,
    body: Div,
    footer: Div,
    on_action: &ActionHandler<FlowAction>,
) -> AnyElement {
    let shell = ModalShell {
        selector: RELEASE_DIALOG_SELECTOR,
        width_px: theme::FORM_DIALOG_WIDTH_PX,
        height_px: theme::RELEASE_DIALOG_HEIGHT_PX,
        focus,
    };
    let sections = ModalSections {
        header: modal_bar().child(section_title(copy::RELEASE_FLOW_TITLE)).child(info_hint(
            RELEASE_HINT_ID,
            copy::RELEASE_FLOW_TITLE,
            copy::RELEASE_APPROVAL_HINT,
        )),
        toolbar: div(),
        body: div().flex_1().min_h_0().child(body.scroll_y_fit(RELEASE_BODY_ID)),
        footer,
    };
    let escape = on_action.clone();
    modal_shell(&shell, sections, move |_, _, cx| {
        escape(FlowAction::Release(ReleaseStartAction::Close), cx)
    })
}
