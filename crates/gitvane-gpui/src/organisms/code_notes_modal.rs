use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, SharedString, div, px};
use gpui_base::v_flex;
use workspace_runtime::code_notes::{CodeNoteEntry, shown_text};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, action_press_if, button, edit_action, meta_text,
    muted_text, press, scroll_column, secondary_button, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    CODE_NOTES_ADD_ID, CODE_NOTES_CANCEL_ID, CODE_NOTES_CLOSE_ID, CODE_NOTES_DISCARD_CONFIRMATION,
    CODE_NOTES_EMPTY_SELECTOR, CODE_NOTES_FIELD_ID, CODE_NOTES_LIST_ID, CODE_NOTES_MODAL_SELECTOR,
    CODE_NOTES_REMOVE_CONFIRMATION, CODE_NOTES_SAVE_ID, code_note_card_id, code_note_edit_id,
    code_note_remove_id,
};
use crate::model::times::{MILLIS_PER_SECOND, epoch_seconds};
use crate::model::{
    CodeNotesAction, CodeNotesModel, ConsequenceView, ManagementConfirmation, NoteComposer,
    NoteTarget, NotesDialog,
};
use crate::molecules::{CommentCard, CommentTime, comment_card};
use crate::organisms::{
    ModalSections, ModalShell, consequence_confirmation_without_shortcut, discard_confirmation,
    modal_bar, modal_empty, modal_footer, modal_shell, modal_title_bar,
};
use crate::shortcuts::{CancelDialog, ConfirmDialog, DIALOG_CONTEXT};
use crate::theme;

pub type CodeNotesHandler = ActionHandler<CodeNotesAction>;

pub fn code_notes_modal(
    model: &CodeNotesModel,
    dialog: &NotesDialog,
    focus: &FocusHandle,
    on_action: &CodeNotesHandler,
) -> AnyElement {
    let back = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: CODE_NOTES_MODAL_SELECTOR,
            width_px: theme::CODE_NOTES_MODAL_WIDTH_PX,
            height_px: theme::CODE_NOTES_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_title_bar(
                copy::CODE_NOTES_TITLE,
                None::<Div>,
                CODE_NOTES_CLOSE_ID,
                copy::CODE_NOTES_CLOSE,
                press(action_click(on_action, CodeNotesAction::Close)),
            ),
            toolbar: toolbar(model, dialog, on_action),
            body: v_flex()
                .flex_1()
                .min_h_0()
                .children(model.refusal().map(|reason| {
                    div().flex_none().px_3().pt_3().child(muted_text(copy::credential_note(reason)))
                }))
                .child(match &dialog.composer {
                    Some(composer) => compose_body(model, composer, on_action),
                    None => list_body(model, dialog, on_action),
                }),
            footer: footer(model, dialog, on_action),
        },
        move |_: &KeyDownEvent, _, cx| back(CodeNotesAction::Back, cx),
    )
}

pub fn code_note_removal_panel(file: &str, on_action: &CodeNotesHandler) -> Div {
    let text = ManagementConfirmation {
        title: copy::CODE_NOTES_REMOVE_TITLE,
        warning: copy::CODE_NOTES_REMOVE_WARNING,
        confirm: copy::CODE_NOTES_REMOVE,
        subject: file.to_owned(),
    };
    consequence_confirmation_without_shortcut(
        CODE_NOTES_REMOVE_CONFIRMATION,
        &text,
        &ConsequenceView::none(),
        Box::new(action_click(on_action, CodeNotesAction::Confirm)),
        Box::new(action_click(on_action, CodeNotesAction::Keep)),
    )
}

pub fn code_note_discard_panel(file: &str, on_action: &CodeNotesHandler) -> Div {
    discard_confirmation(
        CODE_NOTES_DISCARD_CONFIRMATION,
        copy::CODE_NOTES_DISCARD_TITLE,
        file,
        copy::CODE_NOTES_DISCARD_WARNING,
        copy::CODE_NOTES_DISCARD,
        Box::new(action_click(on_action, CodeNotesAction::Confirm)),
        Box::new(action_click(on_action, CodeNotesAction::Keep)),
    )
}

fn toolbar(model: &CodeNotesModel, dialog: &NotesDialog, on_action: &CodeNotesHandler) -> Div {
    modal_bar()
        .child(div().flex_1().min_w_0().truncate().child(muted_text(dialog.file.clone())))
        .child(button(
            ButtonKind::Secondary,
            CODE_NOTES_ADD_ID,
            copy::CODE_NOTES_ADD,
            action_press_if(
                dialog.composer.is_none() && model.refusal().is_none(),
                on_action,
                CodeNotesAction::Compose,
            ),
        ))
}

fn audience(model: &CodeNotesModel) -> &'static str {
    match model.shared() {
        Some(true) => copy::CODE_NOTES_SHARED,
        Some(false) => copy::CODE_NOTES_LOCAL_ONLY,
        None => copy::CODE_NOTES_AUDIENCE_PENDING,
    }
}

fn compose_body(
    model: &CodeNotesModel,
    composer: &NoteComposer,
    on_action: &CodeNotesHandler,
) -> Div {
    let place = match composer.target {
        NoteTarget::Line { line, .. } => Some(copy::code_note_lines(line, line)),
        NoteTarget::File => Some(copy::WHOLE_FILE.to_owned()),
        NoteTarget::Edit(_) => None,
    };
    let refused = model.refusal().is_some();
    let submit = Rc::clone(on_action);
    let cancel = Rc::clone(on_action);
    v_flex()
        .flex_1()
        .min_h_0()
        .p_3()
        .gap_2()
        .key_context(DIALOG_CONTEXT)
        .on_action(move |_: &ConfirmDialog, _, cx| submit(CodeNotesAction::Save, cx))
        .on_action(move |_: &CancelDialog, _, cx| cancel(CodeNotesAction::Back, cx))
        .children(place.map(meta_text))
        .child(
            div().when(refused, |field| field.opacity(theme::DISABLED_OPACITY)).child(
                text_input(
                    CODE_NOTES_FIELD_ID,
                    &composer.text,
                    copy::CODE_NOTES_PLACEHOLDER,
                    edit_action(on_action, CodeNotesAction::Type),
                )
                .multiline(theme::CODE_NOTES_FIELD_HEIGHT_PX)
                .tab_navigates()
                .readonly(composer.saving.is_some() || refused)
                .autofocus(true),
            ),
        )
        .child(muted_text(audience(model)))
}

fn list_body(model: &CodeNotesModel, dialog: &NotesDialog, on_action: &CodeNotesHandler) -> Div {
    let notes: Vec<&CodeNoteEntry> = model.notes(&dialog.file).collect();
    if notes.is_empty() {
        let line = match (model.loaded(), model.failed()) {
            (true, _) => copy::CODE_NOTES_EMPTY,
            (false, true) => copy::CODE_NOTES_LOAD_FAILED,
            (false, false) => copy::CODE_NOTES_LOADING,
        };
        return modal_empty(line, CODE_NOTES_EMPTY_SELECTOR);
    }
    let now = epoch_seconds(SystemTime::now());
    v_flex().flex_1().min_h_0().child(
        scroll_column(CODE_NOTES_LIST_ID)
            .p_3()
            .gap_2()
            .children(notes.into_iter().map(|entry| note_card(model, entry, now, on_action))),
    )
}

fn author(model: &CodeNotesModel, entry: &CodeNoteEntry) -> SharedString {
    let device = &entry.held.device_id;
    if let Some(agent) = &entry.held.note.agent {
        let unknown = entry.unknown_device.then_some(device.as_str());
        return SharedString::from(copy::code_note_agent(&shown_text(agent), unknown));
    }
    match (model.is_own(entry), entry.unknown_device) {
        (true, _) => SharedString::from(copy::CODE_NOTES_OWN),
        (false, true) => SharedString::from(copy::code_note_unknown_device(device)),
        (false, false) => SharedString::from(copy::code_note_device(device)),
    }
}

fn note_card(
    model: &CodeNotesModel,
    entry: &CodeNoteEntry,
    now: i64,
    on_action: &CodeNotesHandler,
) -> Div {
    let note = &entry.held.note;
    let anchor = &note.anchor.anchor;
    let place = match (entry.older_version, anchor.line_start) {
        (true, _) => copy::CODE_NOTES_OLDER.to_owned(),
        (false, 0) => copy::WHOLE_FILE.to_owned(),
        (false, start) => copy::code_note_lines(start, anchor.line_end),
    };
    let allowed = model.refusal().is_none();
    let actions = model.is_own(entry).then(|| {
        div()
            .flex()
            .gap(px(theme::SPACE_12_PX))
            .child(
                text_action(
                    code_note_edit_id(&note.id),
                    copy::CODE_NOTES_EDIT,
                    action_press_if(allowed, on_action, CodeNotesAction::Edit(note.id.clone())),
                )
                .when(!allowed, |action| action.opacity(theme::DISABLED_OPACITY)),
            )
            .child(button(
                ButtonKind::Danger,
                code_note_remove_id(&note.id),
                copy::CODE_NOTES_REMOVE,
                action_press_if(allowed, on_action, CodeNotesAction::AskRemove(note.id.clone())),
            ))
    });
    let body = v_flex()
        .gap_2()
        .child(meta_text(place))
        .child(SharedString::from(shown_text(&note.text)))
        .children(actions)
        .into_any_element();
    comment_card(CommentCard {
        id: code_note_card_id(&note.id).into(),
        author: Some(author(model, entry)),
        time: Some(CommentTime::Millis {
            created_at_millis: note.created_at.saturating_mul(MILLIS_PER_SECOND),
            now,
        }),
        body,
        fold: None,
    })
}

fn footer(model: &CodeNotesModel, dialog: &NotesDialog, on_action: &CodeNotesHandler) -> Div {
    let Some(composer) = &dialog.composer else {
        return div();
    };
    let ready =
        model.refusal().is_none() && composer.saving.is_none() && !composer.text.trim().is_empty();
    modal_footer()
        .justify_end()
        .child(secondary_button(
            CODE_NOTES_CANCEL_ID,
            copy::CANCEL,
            action_click(on_action, CodeNotesAction::Back),
        ))
        .child(button(
            ButtonKind::Primary,
            CODE_NOTES_SAVE_ID,
            copy::CODE_NOTES_SAVE,
            action_press_if(ready, on_action, CodeNotesAction::Save),
        ))
}
