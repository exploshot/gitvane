use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, action_press_if, button, edit_action,
    mono_text, muted_text, secondary_button, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    RELEASE_APPROVE_ID, RELEASE_BODY_ID, RELEASE_CANCEL_ID, RELEASE_DIALOG_SELECTOR,
    RELEASE_PREVIEW_ID, RELEASE_TAG_ID,
};
use crate::model::{FlowAction, FlowField, FlowLibraryModel, ReleaseStartAction, ReleaseStepRow};
use crate::molecules::labeled_input;
use crate::organisms::flow_run_dialog::repository_choices;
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
        .children(tag)
        .children(release.steps().iter().map(step_card))
        .children(
            release.notices().into_iter().map(|notice| mono_text(notice, theme::palette().warning)),
        )
        .children(
            release.blocks().into_iter().map(|block| mono_text(block, theme::palette().danger)),
        )
        .child(muted_text(copy::RELEASE_APPROVAL_NOTE));
    let preview = FlowAction::Release(ReleaseStartAction::Preview);
    let close = FlowAction::Release(ReleaseStartAction::Close);
    let footer = modal_bar()
        .child(secondary_button(
            RELEASE_PREVIEW_ID,
            copy::RELEASE_PREVIEW,
            action_click(on_action, preview),
        ))
        .child(div().flex_1())
        .child(secondary_button(
            RELEASE_CANCEL_ID,
            copy::CANCEL,
            action_click(on_action, close.clone()),
        ))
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
    let shell = ModalShell {
        selector: RELEASE_DIALOG_SELECTOR,
        width_px: theme::FORM_DIALOG_WIDTH_PX,
        height_px: theme::RELEASE_DIALOG_HEIGHT_PX,
        focus,
    };
    let sections = ModalSections {
        header: modal_bar().child(section_title(copy::RELEASE_FLOW_TITLE)),
        toolbar: div(),
        body: div().flex_1().min_h_0().child(body.scroll_y_fit(RELEASE_BODY_ID)),
        footer,
    };
    let escape = on_action.clone();
    Some(modal_shell(&shell, sections, move |_, _, cx| escape(close.clone(), cx)))
}
