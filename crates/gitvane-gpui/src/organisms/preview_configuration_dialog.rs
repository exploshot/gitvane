use crate::organisms::modal;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle};

use crate::atoms::{
    ButtonKind, action_click, button, edit_action, info_hint, muted_text, press, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_FORM_BACKEND_ABOUT_ID, PR_PREVIEW_FORM_CANCEL_ID, PR_PREVIEW_FORM_SAVE_ID,
    PR_PREVIEW_FORM_SELECTOR, PR_PREVIEW_FORM_SETUP_ID,
};
use crate::model::{
    PreviewAction, PreviewField, PreviewForm, PreviewSetupAction, PreviewSide,
    RepositoryPullRequestsAction,
};
use crate::molecules::{content_layout as layout, labeled_input};
use crate::organisms::RepositoryPullRequestsHandler;

pub fn preview_configuration_dialog(
    form: &PreviewForm,
    side: PreviewSide,
    focus: &FocusHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let action = |action: PreviewAction| RepositoryPullRequestsAction::Preview(side, action);
    let row = |field: PreviewField| -> Div {
        let edited = move |text| {
            RepositoryPullRequestsAction::Preview(side, PreviewAction::Edit(field, text))
        };
        let input = labeled_input(
            field.label(),
            text_input(
                field.id(),
                form.text(field),
                field.placeholder(),
                edit_action(on_action, edited),
            )
            .autofocus(field == PreviewField::Start)
            .on_enter_action(on_action, action(PreviewAction::Save)),
        );
        let about = (field == PreviewField::BackendAddress).then(|| {
            let id = PR_PREVIEW_FORM_BACKEND_ABOUT_ID;
            info_hint(id, field.label(), copy::PREVIEW_BACKEND_ABOUT)
        });
        layout::inline(layout::NORMAL).child(input.flex_1()).children(about)
    };
    modal(PR_PREVIEW_FORM_SELECTOR, focus)
        .title(copy::PREVIEW_CONFIGURE)
        .header_extra([text_action(
            PR_PREVIEW_FORM_SETUP_ID,
            copy::PREVIEW_SETUP,
            press(action_click(on_action, action(PreviewAction::Setup(PreviewSetupAction::Open)))),
        )])
        .body(
            layout::column(layout::NORMAL)
                .children(PreviewField::ALL.map(row))
                .children(form.recipe().iter().cloned().map(muted_text))
                .child(muted_text(copy::PREVIEW_CONFIGURE_HELP))
                .children(
                    form.removes_comments()
                        .then(|| muted_text(copy::COMMON_SAVING_REMOVES_THE_COMMENTS_FROM_GITVANE)),
                ),
        )
        .cancel(
            on_action,
            [PR_PREVIEW_FORM_CANCEL_ID, copy::COMMON_CANCEL.as_str()],
            action(PreviewAction::CancelEdit),
            button(
                ButtonKind::Primary,
                PR_PREVIEW_FORM_SAVE_ID,
                copy::COMMON_SAVE,
                press(action_click(on_action, action(PreviewAction::Save))),
            ),
        )
        .show()
}
