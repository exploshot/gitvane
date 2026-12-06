use std::rc::Rc;
use std::time::SystemTime;

use gpui::{AnyElement, App, Context, FocusHandle, ScrollHandle, Window, point, px};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::SubmoduleModalAction;
use crate::model::times::epoch_seconds;
use crate::organisms::{SubmoduleModal, SubmoduleModalHandler, submodule_modal};

pub(super) struct SubmoduleModalState {
    focus: FocusHandle,
    scroll: ScrollHandle,
    focus_pending: bool,
}

impl SubmoduleModalState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { focus: cx.focus_handle(), scroll: ScrollHandle::new(), focus_pending: false }
    }

    pub(super) fn open(&mut self) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.focus_pending = true;
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
    }
}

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
                self.submodule_modal.scroll.set_offset(point(px(0.0), px(0.0)));
            }
            SubmoduleModalAction::Select(index) => {
                self.management.history_mut().select(index);
            }
            SubmoduleModalAction::Manage(action) => self.management_action(action, cx),
        }
        cx.notify();
    }

    pub(super) fn load_submodule_history(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.management.inspected_path().map(str::to_owned) else {
            return;
        };
        let Some((workdir, head)) = self.management.submodule_history_target() else {
            self.management.history_mut().set(Vec::new(), false);
            return;
        };
        self.management.history_mut().begin();
        let reading = self.runtime.submodule_history(self.path.join(workdir), head);
        self.spawn_tracked(
            copy::JOB_LOADING_SUBMODULE_HISTORY,
            reading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok((nodes, more)) => view.management.apply_history(&path, nodes, more),
                    Err(error) => {
                        view.management.fail_history(&path);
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
