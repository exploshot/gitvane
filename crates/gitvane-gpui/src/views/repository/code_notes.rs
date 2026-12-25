use std::rc::Rc;

use gpui::{AnyElement, App, Context, FocusHandle, Styled};

use super::modal_focus::ModalFocus;
use super::{RepositoryView, guarded_overlay};
use crate::copy;
use crate::model::{CodeNoteChange, CodeNotesAction, CodeNotesModel, NoteLine, NoteTarget};
use crate::organisms::{CodeNotesHandler, code_note_removal_panel, code_notes_modal, modal_frame};
use crate::runtime::local_path;

pub(super) struct CodeNotesState {
    pub(super) model: CodeNotesModel,
    pub(super) modal: ModalFocus,
    removal_focus: FocusHandle,
}

impl CodeNotesState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: CodeNotesModel::default(),
            modal: ModalFocus::new(cx),
            removal_focus: cx.focus_handle(),
        }
    }
}

impl RepositoryView {
    pub(super) fn code_notes_open(&self) -> bool {
        self.code_notes.model.dialog().is_some()
    }

    pub(super) fn load_code_notes(&mut self, cx: &mut Context<Self>) {
        let checkout = self.shown_path();
        if local_path(&checkout).is_err() {
            return;
        }
        let generation = self.code_notes.model.begin(&checkout);
        let loading = self.runtime.code_notes(checkout);
        self.spawn_loading(copy::JOB_LOADING_CODE_NOTES, loading, cx, move |view, outcome, cx| {
            if let Some(error) = view.code_notes.model.apply(generation, outcome) {
                view.report_operation_error(copy::CODE_NOTES_LOAD_FAILED, &error, cx);
            }
        });
    }

    pub(super) fn open_code_notes(
        &mut self,
        file: String,
        target: Option<NoteTarget>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = local_path(&self.shown_path()) {
            self.report_operation_error(copy::CODE_NOTES_LOAD_FAILED, &error, cx);
            return;
        }
        self.load_code_notes(cx);
        self.code_notes.model.open(file, target);
        self.code_notes.modal.open();
        cx.notify();
    }

    pub(super) fn add_note_on_line(&mut self, line: NoteLine, cx: &mut Context<Self>) {
        let NoteLine { path, line, blob } = line;
        let target = Some(NoteTarget::New(Some(line)));
        let Some(blob) = blob else {
            self.open_code_notes(path, target, cx);
            return;
        };
        let checkout = self.shown_path();
        let checking = self.runtime.code_note_line_current(checkout.clone(), path.clone(), blob);
        self.spawn_tracked(
            copy::JOB_CHECKING_CODE_NOTE_LINE,
            checking,
            cx,
            move |view, outcome, cx| {
                if view.shown_path() != checkout {
                    return;
                }
                match outcome {
                    Ok(true) => view.open_code_notes(path, target, cx),
                    Ok(false) => view.warn(copy::CODE_NOTES_OTHER_VERSION, None, cx),
                    Err(error) => {
                        view.report_operation_error(copy::CODE_NOTES_LOAD_FAILED, &error, cx)
                    }
                }
            },
        );
    }

    fn code_notes_action(&mut self, action: CodeNotesAction, cx: &mut Context<Self>) {
        let model = &mut self.code_notes.model;
        match action {
            CodeNotesAction::Close => model.close(),
            CodeNotesAction::Compose => model.compose(),
            CodeNotesAction::Edit(id) => model.edit(id),
            CodeNotesAction::Type(text) => model.type_text(text),
            CodeNotesAction::Discard => {
                model.discard();
                self.code_notes.modal.open();
            }
            CodeNotesAction::AskRemove(id) => model.ask_remove(id),
            CodeNotesAction::KeepNote => {
                model.keep_note();
                self.code_notes.modal.open();
            }
            CodeNotesAction::Save => {
                if let Some(change) = model.take_change() {
                    self.write_code_note(change, copy::CODE_NOTES_SAVE_FAILED, cx);
                }
            }
            CodeNotesAction::Remove => {
                if let Some(change) = model.take_removal() {
                    self.code_notes.modal.open();
                    self.write_code_note(change, copy::CODE_NOTES_REMOVE_FAILED, cx);
                }
            }
        }
        cx.notify();
    }

    fn write_code_note(
        &mut self,
        change: CodeNoteChange,
        failure: &'static str,
        cx: &mut Context<Self>,
    ) {
        let checkout = self.code_notes.model.checkout().to_path_buf();
        let writing = self.runtime.change_code_note(checkout, change);
        self.spawn_tracked(copy::JOB_SAVING_CODE_NOTE, writing, cx, move |view, outcome, cx| {
            if let Err(error) = &outcome {
                view.report_operation_error(failure, error, cx);
            }
            view.code_notes.model.saved(outcome.is_ok());
            if outcome.is_ok() {
                view.code_notes.modal.open();
                view.load_code_notes(cx);
            }
            cx.notify();
        });
    }

    fn code_notes_handler(cx: &mut Context<Self>) -> CodeNotesHandler {
        let entity = cx.entity();
        Rc::new(move |action, cx| entity.update(cx, |view, cx| view.code_notes_action(action, cx)))
    }

    pub(super) fn code_notes_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = &self.code_notes.model;
        let dialog = model.dialog()?;
        let focus = &self.code_notes.modal.focus;
        Some(code_notes_modal(model, dialog, focus, &Self::code_notes_handler(cx)))
    }

    pub(super) fn code_note_removal_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.code_notes.model.dialog()?;
        dialog.removing.as_ref()?;
        let panel = code_note_removal_panel(&dialog.file, &Self::code_notes_handler(cx));
        Some(guarded_overlay(
            modal_frame(panel).bg(gpui::transparent_black()),
            &self.code_notes.removal_focus,
            cx,
            |view, _, cx| view.code_notes_action(CodeNotesAction::KeepNote, cx),
        ))
    }
}
