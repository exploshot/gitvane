use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, ScrollHandle, SharedString, div, px};

use super::modal_overlay::{ModalSections, ModalShell, modal_bar, modal_shell};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, offline_markdown,
    press_if, scrollbar_frame, section_title, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    NEW_PR_BASE_ID, NEW_PR_BODY_ID, NEW_PR_CANCEL_ID, NEW_PR_CREATE_ID, NEW_PR_DRAFT_ID,
    NEW_PR_FORM_SELECTOR, NEW_PR_PREVIEW_ID, NEW_PR_PUSH_ID, NEW_PR_SCROLL_ID, NEW_PR_TITLE_ID,
};
use crate::model::{NewPullRequestAction, NewPullRequestForm};
use crate::molecules::content_layout as layout;
use crate::molecules::{SelectState, labeled_input, select_row};
use crate::theme;

pub fn new_pull_request_modal(
    form: &NewPullRequestForm,
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<NewPullRequestAction>,
) -> Option<AnyElement> {
    let offer = form.shown()?;
    let idle = !form.busy();
    let base = select_row(
        NEW_PR_BASE_ID,
        copy::NEW_PR_BASE_FIELD,
        SharedString::from(offer.base_branch.clone()),
        SelectState { open: form.base_menu(), enabled: idle && !offer.bases.is_empty() },
        NewPullRequestAction::SetBaseMenu,
        offer
            .bases
            .iter()
            .map(|base| {
                (SharedString::from(base.clone()), NewPullRequestAction::Base(base.clone()))
            })
            .collect(),
        on_action,
    );
    let title = labeled_input(
        copy::NEW_PR_TITLE_FIELD,
        text_input(
            NEW_PR_TITLE_ID,
            form.title(),
            copy::NEW_PR_TITLE_PLACEHOLDER,
            edit_action(on_action, NewPullRequestAction::Title),
        )
        .autofocus(true),
    );
    let fields = layout::column(layout::NORMAL)
        .child(base)
        .child(title)
        .child(description(form, on_action))
        .child(
            layout::inline(layout::NORMAL)
                .child(toggle(
                    NEW_PR_DRAFT_ID,
                    form.draft(),
                    press_if(idle, action_click(on_action, NewPullRequestAction::ToggleDraft)),
                ))
                .child(muted_text(copy::NEW_PR_DRAFT)),
        )
        .children(offer.push_needed.then(|| muted_text(copy::NEW_PR_PUSH_HINT)))
        .children(form.unsure().then(|| muted_text(copy::NEW_PR_UNSURE)));
    let footer = modal_bar()
        .justify_end()
        .child(button(
            ButtonKind::Secondary,
            NEW_PR_CANCEL_ID,
            copy::CANCEL,
            press_if(idle, action_click(on_action, NewPullRequestAction::Cancel)),
        ))
        .children(offer.push_needed.then(|| {
            button(
                ButtonKind::Primary,
                NEW_PR_PUSH_ID,
                copy::NEW_PR_PUSH,
                press_if(idle, action_click(on_action, NewPullRequestAction::Push)),
            )
        }))
        .child(button(
            ButtonKind::Primary,
            NEW_PR_CREATE_ID,
            copy::NEW_PR_CREATE,
            press_if(form.can_create(), action_click(on_action, NewPullRequestAction::Create)),
        ));
    let escape = Rc::clone(on_action);
    Some(modal_shell(
        &ModalShell {
            selector: NEW_PR_FORM_SELECTOR,
            width_px: theme::NEW_PR_MODAL_WIDTH_PX,
            height_px: theme::NEW_PR_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_bar().child(section_title(copy::NEW_PR_TITLE)),
            toolbar: div(),
            body: div().flex().flex_1().min_h_0().p_3().child(scrollbar_frame(
                NEW_PR_SCROLL_ID,
                scroll,
                div().id(NEW_PR_SCROLL_ID).child(fields),
            )),
            footer,
        },
        move |_, _, cx| escape(NewPullRequestAction::Escape, cx),
    ))
}

fn description(form: &NewPullRequestForm, on_action: &ActionHandler<NewPullRequestAction>) -> Div {
    let switch = button(
        ButtonKind::Secondary,
        NEW_PR_PREVIEW_ID,
        if form.preview() { copy::NEW_PR_WRITE } else { copy::NEW_PR_PREVIEW },
        Some(action_click(on_action, NewPullRequestAction::TogglePreview)),
    );
    let text = if form.preview() {
        div()
            .h(px(theme::NEW_PR_BODY_HEIGHT_PX))
            .overflow_hidden()
            .child(offline_markdown(NEW_PR_BODY_ID, form.body().to_owned()))
    } else {
        div().child(
            text_input(
                NEW_PR_BODY_ID,
                form.body(),
                copy::NEW_PR_BODY_PLACEHOLDER,
                edit_action(on_action, NewPullRequestAction::Body),
            )
            .multiline(theme::NEW_PR_BODY_HEIGHT_PX)
            .tab_navigates(),
        )
    };
    layout::column(layout::COMPACT)
        .child(
            layout::inline(layout::NORMAL)
                .justify_between()
                .child(muted_text(copy::NEW_PR_BODY_FIELD))
                .child(switch),
        )
        .child(text)
}
