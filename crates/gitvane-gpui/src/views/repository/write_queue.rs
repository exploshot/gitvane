use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AsyncApp, Context, Entity, WeakEntity};

use crate::messages::MessageCentre;
use crate::runtime::RuntimeFuture;

pub(super) struct WriteQueue<T> {
    running: bool,
    pending: Option<T>,
}

impl<T> Default for WriteQueue<T> {
    fn default() -> Self {
        Self { running: false, pending: None }
    }
}

impl<T: 'static> WriteQueue<T> {
    pub(super) fn spawn<V: 'static>(
        queue: &Rc<RefCell<Self>>,
        mut write: T,
        failure: &'static str,
        messages: Entity<MessageCentre>,
        save: impl Fn(T) -> RuntimeFuture<()> + 'static,
        cx: &mut Context<V>,
    ) {
        {
            let mut state = queue.borrow_mut();
            if state.running {
                state.pending = Some(write);
                return;
            }
            state.running = true;
        }
        let queue = Rc::clone(queue);
        cx.spawn(async move |_: WeakEntity<V>, cx: &mut AsyncApp| {
            loop {
                if let Err(error) = save(write).await {
                    messages.update(cx, |messages, cx| {
                        messages.push(failure, Some(error.to_string()), cx)
                    });
                }
                let mut state = queue.borrow_mut();
                let Some(next) = state.pending.take() else {
                    state.running = false;
                    return;
                };
                write = next;
            }
        })
        .detach();
    }
}
