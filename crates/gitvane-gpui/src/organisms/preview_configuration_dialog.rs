use crate::organisms::modal;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle};

use crate::atoms::{ButtonKind, action_click, button, edit_action, muted_text, press, text_input};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_FORM_CANCEL_ID, PR_PREVIEW_FORM_SAVE_ID, PR_PREVIEW_FORM_SELECTOR,
};
use crate::model::{
    PreviewAction, PreviewField, PreviewForm, PreviewSide, RepositoryPullRequestsAction,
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
        labeled_input(
            field.label(),
            text_input(
                field.id(),
                form.text(field),
                field.placeholder(),
                edit_action(on_action, edited),
            )
            .autofocus(field == PreviewField::Start)
            .on_enter_action(on_action, action(PreviewAction::Save)),
        )
    };
    modal(PR_PREVIEW_FORM_SELECTOR, focus)
        .title(copy::PREVIEW_CONFIGURE)
        .body(
            layout::column(layout::NORMAL)
                .children(PreviewField::ALL.map(row))
                .child(muted_text(copy::PREVIEW_CONFIGURE_HELP))
                .children(
                    form.removes_comments()
                        .then(|| muted_text(copy::PREVIEW_CONFIGURE_REMOVES_COMMENTS)),
                ),
        )
        .cancel(
            on_action,
            [PR_PREVIEW_FORM_CANCEL_ID, copy::CANCEL],
            action(PreviewAction::CancelEdit),
            button(
                ButtonKind::Primary,
                PR_PREVIEW_FORM_SAVE_ID,
                copy::PREVIEW_CONFIGURE_SAVE,
                press(action_click(on_action, action(PreviewAction::Save))),
            ),
        )
        .show()
}
