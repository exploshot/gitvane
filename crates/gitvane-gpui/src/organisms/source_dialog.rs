use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, section_title};
use crate::copy;
use crate::element_ids::{
    SOURCE_BROWSE_ID, SOURCE_DIALOG_CANCEL_ID, SOURCE_DIALOG_SELECTOR, SOURCE_SUBMIT_ID,
    source_field_id,
};
use crate::model::{SourceDialogAction, SourceField, SourceForm, SourceKind};
use crate::molecules::{FIELD_MIN_HEIGHT_PX, labeled_input};
use crate::theme;

fn field_row(
    form: &SourceForm,
    field: SourceField,
    on_action: &ActionHandler<SourceDialogAction>,
) -> Div {
    let id = source_field_id(field.slug());
    let selector = id.to_string();
    div().debug_selector(move || selector).child(labeled_input(
        id,
        field.label(),
        form.text(field),
        field.placeholder(),
        form.focused() == Some(field),
        FIELD_MIN_HEIGHT_PX,
        action_click(on_action, SourceDialogAction::Focus(field)),
    ))
}

fn button(
    id: &'static str,
    label: &'static str,
    action: SourceDialogAction,
    on_action: &ActionHandler<SourceDialogAction>,
) -> Div {
    div().debug_selector(|| id.to_owned()).child(action_button(
        id,
        label,
        true,
        action_click(on_action, action),
    ))
}

pub fn source_dialog(form: &SourceForm, on_action: &ActionHandler<SourceDialogAction>) -> Div {
    let kind = form.kind();
    let palette = theme::palette();
    let browse = (kind == SourceKind::Clone).then(|| {
        button(SOURCE_BROWSE_ID, copy::CLONE_BROWSE, SourceDialogAction::Browse, on_action)
    });
    div()
        .debug_selector(|| SOURCE_DIALOG_SELECTOR.to_owned())
        .w(px(theme::SOURCE_DIALOG_WIDTH_PX))
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_raised))
        .child(section_title(kind.title()))
        .children(kind.fields().iter().map(|field| field_row(form, *field, on_action)))
        .child(
            div()
                .flex()
                .gap_2()
                .child(button(
                    SOURCE_SUBMIT_ID,
                    kind.submit_label(),
                    SourceDialogAction::Submit,
                    on_action,
                ))
                .children(browse)
                .child(button(
                    SOURCE_DIALOG_CANCEL_ID,
                    copy::DIALOG_CANCEL,
                    SourceDialogAction::Cancel,
                    on_action,
                )),
        )
}
