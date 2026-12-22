use std::rc::Rc;
use std::time::SystemTime;

use gpui::{AnyElement, Context};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::times::epoch_seconds;
use crate::model::{Listing, SubmoduleModalAction, SubmodulePage};
use crate::organisms::{SubmoduleModal, SubmoduleModalHandler, submodule_modal};

impl RepositoryView {
    pub(super) fn submodule_modal_open(&self) -> bool {
        self.management.submodule_inspector().is_some()
            && matches!(self.state, RepositoryState::Ready(_))
    }

    pub(super) fn submodule_modal_action(
        &mut self,
        action: SubmoduleModalAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            SubmoduleModalAction::Query(query) => {
                self.management.history_mut().set_query(query);
                self.submodule_modal.rewind();
            }
            SubmoduleModalAction::Select(index) => {
                self.management.history_mut().select(index);
            }
            SubmoduleModalAction::LoadMore => {
                if self.management.history_mut().grow() {
                    self.load_submodule_history(cx);
                }
            }
            SubmoduleModalAction::Manage(action) => self.management_action(action, cx),
        }
        cx.notify();
    }

    pub(super) fn load_submodule_history(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.management.inspected_path().map(str::to_owned) else {
            return;
        };
        let Some(head) = self.management.submodule_history_head() else {
            let refs = Listing::Pending;
            self.management
                .apply_history(&path, SubmodulePage { nodes: Vec::new(), more: false, refs });
            return;
        };
        let limit = self.management.history().limit();
        let reading = self.runtime.submodule_history(self.path.clone(), path.clone(), head, limit);
        self.spawn_tracked(
            copy::JOB_LOADING_SUBMODULE_HISTORY,
            reading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(page) => {
                        if let Some(error) = page.refs.failure() {
                            view.report_operation_error(copy::SUBMODULE_REFS_FAILED, error, cx);
                        }
                        view.management.apply_history(&path, page);
                    }
                    Err(error) => {
                        view.management.fail_history(&path, error.clone());
                        view.report_operation_error(copy::SUBMODULE_HISTORY_FAILED, &error, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn submodule_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.submodule_modal_open() {
            return None;
        }
        let view = self.management.submodule_inspector()?;
        let stashes = match &self.state {
            RepositoryState::Ready(data) => data.stashes.as_slice(),
            _ => &[],
        };
        let entity = cx.entity();
        let on_action: SubmoduleModalHandler = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.submodule_modal_action(action, cx))
        });
        Some(submodule_modal(
            &SubmoduleModal {
                can_checkout: self.management.can_checkout(view.checkout_index),
                view: &view,
                history: self.management.history(),
                picture: &|email| self.graph.picture_of(email),
                confirmation: self.management.confirmation(stashes),
                consequence: &self.management.consequence_view(),
                now: epoch_seconds(SystemTime::now()),
                focus: &self.submodule_modal.focus,
                scroll: &self.submodule_modal.scroll,
            },
            &on_action,
        ))
    }
}
