use std::path::PathBuf;
use texts::Caption;

use gpui::{AnyElement, App, Context, FocusHandle};

use super::modal_focus::ModalFocus;
use super::tracked::LoadKind;
use super::{RepositoryView, confirmation_overlay};
use crate::copy;
use crate::model::{
    CodeNoteChange, CodeNotesAction, CodeNotesModel, NoteConfirmation, NoteLine, NoteTarget,
};
use crate::organisms::{code_note_discard_panel, code_note_removal_panel, code_notes_modal};
use crate::runtime::local_path;
use crate::views::bind;

pub(super) struct CodeNotesState {
    pub(super) model: CodeNotesModel,
    pub(super) modal: ModalFocus,
    confirmation_focus: FocusHandle,
}

impl CodeNotesState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: CodeNotesModel::default(),
            modal: ModalFocus::new(cx),
            confirmation_focus: cx.focus_handle(),
        }
    }
}

impl RepositoryView {
    pub(super) fn code_notes_open(&self) -> bool {
        self.code_notes.model.dialog().is_some()
    }

    pub(super) fn notes_checkout(&self) -> PathBuf {
        match self.diff.checkout() {
            _ if self.code_notes_open() => self.code_notes.model.checkout().to_path_buf(),
            Some(checkout) => checkout.to_path_buf(),
            None => self.shown_path(),
        }
    }

    pub(super) fn load_code_notes(&mut self, cx: &mut Context<Self>) {
        self.load_code_notes_of(self.notes_checkout(), cx);
    }

    fn load_code_notes_of(&mut self, checkout: PathBuf, cx: &mut Context<Self>) {
        if local_path(&checkout).is_err() {
            return;
        }
        if self.code_notes.model.checkout() == checkout && self.coalesced(LoadKind::CodeNotes) {
            return;
        }
        let generation = self.code_notes.model.begin(&checkout);
        let loading = self.runtime.code_notes(checkout, self.code_notes.model.identity());
        self.spawn_single_flight(
            LoadKind::CodeNotes,
            copy::JOB_LOADING_CODE_NOTES,
            loading,
            cx,
            move |view, outcome, cx| {
                if let Some(error) = view.code_notes.model.apply(generation, outcome) {
                    view.report_operation_error(copy::CODE_NOTES_LOAD_FAILED, &error, cx);
                }
            },
        );
    }

    pub(super) fn open_code_notes(
        &mut self,
        checkout: PathBuf,
        file: String,
        target: Option<NoteTarget>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = local_path(&checkout) {
            self.report_operation_error(copy::CODE_NOTES_LOAD_FAILED, &error, cx);
            return;
        }
        self.load_code_notes_of(checkout, cx);
        self.code_notes.model.open(file, target);
        self.code_notes.modal.open();
        self.check_code_note_store(cx);
        cx.notify();
    }

    fn check_code_note_store(&mut self, cx: &mut Context<Self>) {
        let checkout = self.code_notes.model.checkout().to_path_buf();
        let checking = self.runtime.code_note_store_refusal(checkout);
        self.spawn_tracked(
            copy::JOB_CHECKING_CODE_NOTE_STORE.as_str(),
            checking,
            cx,
            |view, outcome, cx| match outcome {
                Ok(refusal) => {
                    view.code_notes.model.refuse(refusal);
                    cx.notify();
                }
                Err(error) => view.report_operation_error(copy::CODE_NOTES_LOAD_FAILED, &error, cx),
            },
        );
    }

    pub(super) fn add_note_on_line(&mut self, line: NoteLine, cx: &mut Context<Self>) {
        let NoteLine { path, line, blob } = line;
        let checkout = self.notes_checkout();
        let checking = self.runtime.code_note_line_blob(checkout.clone(), path.clone(), blob);
        self.spawn_tracked(
            copy::JOB_CHECKING_CODE_NOTE_LINE.as_str(),
            checking,
            cx,
            move |view, outcome, cx| {
                if view.notes_checkout() != checkout {
                    return;
                }
                match outcome {
                    Ok(Some(checked)) => {
                        let target = NoteTarget::Line { line, checked };
                        view.open_code_notes(checkout, path, Some(target), cx);
                    }
                    Ok(None) => view.warn(copy::CODE_NOTES_OTHER_VERSION, None, cx),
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
            CodeNotesAction::Close => model.leave(true),
            CodeNotesAction::Back => {
                model.leave(false);
                self.refocus_code_notes();
            }
            CodeNotesAction::Compose => model.compose(),
            CodeNotesAction::Edit(id) => model.edit(id),
            CodeNotesAction::Type(text) => model.type_text(text),
            CodeNotesAction::AskRemove(id) => model.ask_remove(id),
            CodeNotesAction::Keep => {
                model.keep();
                self.refocus_code_notes();
            }
            CodeNotesAction::Save => {
                if let Some((save, change)) = model.take_change() {
                    self.write_code_note(change, Some(save), copy::CODE_NOTES_SAVE_FAILED, cx);
                }
            }
            CodeNotesAction::Confirm => {
                let change = model.confirm();
                self.refocus_code_notes();
                if let Some(change) = change {
                    self.write_code_note(change, None, copy::CODE_NOTES_REMOVE_FAILED, cx);
                }
            }
        }
        cx.notify();
    }

    fn refocus_code_notes(&mut self) {
        if self.code_notes_open() {
            self.code_notes.modal.open();
        }
    }

    fn write_code_note(
        &mut self,
        change: CodeNoteChange,
        save: Option<u64>,
        failure: impl Into<Caption>,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        let checkout = self.code_notes.model.checkout().to_path_buf();
        let writing = self.runtime.change_code_note(checkout, change);
        self.spawn_tracked(
            copy::JOB_SAVING_CODE_NOTE.as_str(),
            writing,
            cx,
            move |view, outcome, cx| {
                if let Err(error) = &outcome {
                    view.report_operation_error(failure, error, cx);
                }
                if view.code_notes.model.saved(save, outcome.is_ok()) {
                    view.refocus_code_notes();
                }
                if outcome.is_ok() {
                    view.load_code_notes(cx);
                }
                cx.notify();
            },
        );
    }

    pub(super) fn code_notes_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = &self.code_notes.model;
        let dialog = model.dialog()?;
        let focus = &self.code_notes.modal.focus;
        Some(code_notes_modal(model, dialog, focus, &bind(&cx.entity(), Self::code_notes_action)))
    }

    pub(super) fn code_note_confirmation_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.code_notes.model.dialog()?;
        let handler = bind(&cx.entity(), Self::code_notes_action);
        let panel = match dialog.confirming.as_ref()? {
            NoteConfirmation::Remove(_) => code_note_removal_panel(&dialog.file, &handler),
            NoteConfirmation::Discard { .. } => code_note_discard_panel(&dialog.file, &handler),
        };
        let focus = &self.code_notes.confirmation_focus;
        Some(confirmation_overlay(panel, focus, cx, |view, _, cx| {
            view.code_notes_action(CodeNotesAction::Keep, cx)
        }))
    }
}
