use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AsyncApp, Context, Entity, Task, WeakEntity};
use store::SavedPaneWidths;

use super::repository::WriteQueue;
use crate::messages::{MessageCentre, deliver_from_task, failure_detail};
use crate::runtime::RuntimeFuture;

pub(super) struct PanePersistence {
    queue: Rc<RefCell<WriteQueue<SavedPaneWidths>>>,
    restore: Option<Task<()>>,
    save: Rc<dyn Fn(SavedPaneWidths) -> RuntimeFuture<()>>,
    messages: Entity<MessageCentre>,
    failure: ::texts::Text,
}

impl PanePersistence {
    pub fn new<V: 'static>(
        loading: RuntimeFuture<Option<SavedPaneWidths>>,
        save: impl Fn(SavedPaneWidths) -> RuntimeFuture<()> + 'static,
        failures: [::texts::Text; 2],
        messages: Entity<MessageCentre>,
        apply: impl FnOnce(&mut V, SavedPaneWidths, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Self {
        let errors = messages.clone();
        let restore =
            cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| match loading.await {
                Ok(Some(saved)) => {
                    if let Some(view) = this.upgrade() {
                        view.update(cx, |view, cx| {
                            apply(view, saved, cx);
                            cx.notify();
                        });
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    deliver_from_task(&errors, failures[0], Some(failure_detail(&error)), cx);
                }
            });
        Self {
            queue: Rc::default(),
            restore: Some(restore),
            save: Rc::new(save),
            messages,
            failure: failures[1],
        }
    }

    pub fn cancel_restore(&mut self) {
        self.restore = None;
    }

    pub fn save<V: 'static>(&mut self, widths: SavedPaneWidths, cx: &mut Context<V>) {
        self.cancel_restore();
        let save = self.save.clone();
        WriteQueue::spawn(
            &self.queue,
            widths,
            self.failure,
            self.messages.clone(),
            move |widths| save(widths),
            cx,
        );
    }
}

macro_rules! split_drag_host {
    ($view:ty) => {
        impl $view {
            fn begin_drag(
                &mut self,
                side: $crate::model::SplitSide,
                width: f32,
                event: &gpui::MouseDownEvent,
                cx: &mut gpui::Context<Self>,
            ) {
                self.pane_persistence.cancel_restore();
                let pointer = side.pointer(event.position);
                self.drag = Some($crate::model::SplitDrag::begin(side, pointer, width));
                cx.notify();
            }

            fn drag_to(&mut self, event: &gpui::MouseMoveEvent, cx: &mut gpui::Context<Self>) {
                let Some(drag) = self.drag else {
                    return;
                };
                if event.pressed_button == Some(gpui::MouseButton::Left) {
                    let side = drag.side();
                    let width = drag.size_at(side.pointer(event.position));
                    self.set_split_width(side, width, cx);
                } else {
                    self.end_drag(cx);
                }
                cx.notify();
            }

            fn end_drag(&mut self, cx: &mut gpui::Context<Self>) {
                if self.drag.take().is_some() {
                    self.save_panes(cx);
                }
                cx.notify();
            }
        }
    };
}

pub(super) use split_drag_host;
