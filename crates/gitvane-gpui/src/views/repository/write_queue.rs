use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::Result;

use super::operations::push_failure;
use crate::messages::MessageCentre;

pub(in crate::views) struct WriteQueue<T> {
    running: bool,
    pending: Option<T>,
}

impl<T> Default for WriteQueue<T> {
    fn default() -> Self {
        Self { running: false, pending: None }
    }
}

impl<T: 'static> WriteQueue<T> {
    pub(in crate::views) fn spawn<V: 'static, F: Future<Output = Result<()>> + 'static>(
        queue: &Rc<RefCell<Self>>,
        mut write: T,
        failure: &'static str,
        messages: Entity<MessageCentre>,
        save: impl Fn(T) -> F + 'static,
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
                    push_failure(&messages, failure, &error, cx);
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
