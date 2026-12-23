use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FocusHandle, Window, div};

use super::guarded_destructive_overlay;
use super::modal_focus::ModalFocus;
use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::times::epoch_seconds;
use crate::model::{DiscardsModalAction, DiscardsModalModel};
use crate::organisms::{
    DiscardsModal, DiscardsModalHandler, discards_delete_confirmation_panel, discards_modal,
};
use workspace_runtime::mutations::MutationOperation;

pub(super) struct DiscardsModalState {
    pub(super) model: DiscardsModalModel,
    pub(super) modal: ModalFocus,
    delete_focus: FocusHandle,
    open: bool,
    path: PathBuf,
}

impl DiscardsModalState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: DiscardsModalModel::default(),
            modal: ModalFocus::new(cx),
            delete_focus: cx.focus_handle(),
            open: false,
            path: PathBuf::new(),
        }
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        self.modal.take_focus(window, cx);
    }
}

impl RepositoryView {
    pub(super) fn discards_modal_open(&self) -> bool {
        self.discards_modal.open && matches!(self.state, RepositoryState::Ready(_))
    }

    pub(super) fn open_discards_modal(&mut self, cx: &mut Context<Self>) {
        self.discards_modal.open = true;
        self.discards_modal.path = self.shown_path();
        self.discards_modal.model.reset();
        self.discards_modal.modal.open();
        self.load_discards(cx);
        cx.notify();
    }

    fn close_discards_modal(&mut self, cx: &mut Context<Self>) {
        self.discards_modal.open = false;
        cx.notify();
    }

    fn load_discards(&mut self, cx: &mut Context<Self>) {
        let listing = self.runtime.list_discards(self.discards_modal.path.clone());
        self.spawn_tracked(copy::DISCARDS_LOADING, listing, cx, |view, outcome, cx| {
            if let Err(error) = &outcome {
                view.report_operation_error(copy::DISCARDS_LOAD_FAILED, error, cx);
            }
            view.discards_modal.model.apply(outcome);
            cx.notify();
        });
    }

    pub(super) fn discards_modal_action(
        &mut self,
        action: DiscardsModalAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            DiscardsModalAction::Close => self.close_discards_modal(cx),
            DiscardsModalAction::Restore(id) => {
                self.restore_discard(id, self.discards_modal.path.clone(), cx)
            }
            DiscardsModalAction::AskDelete(id) => {
                self.discards_modal.model.ask_delete(id);
                cx.notify();
            }
            DiscardsModalAction::CancelDelete => {
                self.discards_modal.model.cancel_delete();
                cx.notify();
            }
            DiscardsModalAction::ConfirmDelete => self.delete_discard(cx),
        }
    }

    fn delete_discard(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.discards_modal.model.take_delete_confirm() else {
            return;
        };
        let deleting = self.runtime.mutate_all(
            self.discards_modal.path.clone(),
            vec![MutationOperation::DeleteDiscard { id: id.clone() }],
        );
        self.spawn_tracked(copy::JOB_DELETING_DISCARD, deleting, cx, move |view, outcome, cx| {
            match outcome {
                Ok(_) => view.discards_modal.model.remove_entry(&id),
                Err(error) => view.report_operation_error(copy::DISCARDS_DELETE_FAILED, &error, cx),
            }
            cx.notify();
        });
    }

    pub(super) fn discards_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.discards_modal_open() {
            return None;
        }
        let entity = cx.entity();
        let on_action: DiscardsModalHandler = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.discards_modal_action(action, cx))
        });
        let shell = discards_modal(
            &DiscardsModal {
                model: &self.discards_modal.model,
                now: epoch_seconds(SystemTime::now()),
                focus: &self.discards_modal.modal.focus,
                scroll: &self.discards_modal.modal.scroll,
            },
            &on_action,
        );
        let delete_overlay = self.discards_modal.model.delete_confirm().map(|id| {
            let panel =
                discards_delete_confirmation_panel(&self.discards_modal.model, id, &on_action);
            guarded_destructive_overlay(
                panel,
                &self.discards_modal.delete_focus,
                cx,
                |view, _, cx| view.discards_modal_action(DiscardsModalAction::CancelDelete, cx),
            )
        });
        Some(div().child(shell).children(delete_overlay).into_any_element())
    }
}
