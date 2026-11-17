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

impl<T> WriteQueue<T> {
    pub(super) fn submit(&mut self, write: T) -> Option<T> {
        if self.running {
            self.pending = Some(write);
            return None;
        }
        self.running = true;
        Some(write)
    }

    pub(super) fn next(&mut self) -> Option<T> {
        let next = self.pending.take();
        self.running = next.is_some();
        next
    }

    pub(super) fn spawn<V: 'static>(
        queue: &Rc<RefCell<Self>>,
        write: T,
        failure: &'static str,
        messages: Entity<MessageCentre>,
        save: impl Fn(T) -> RuntimeFuture<()> + 'static,
        cx: &mut Context<V>,
    ) where
        T: 'static,
    {
        let Some(mut write) = queue.borrow_mut().submit(write) else {
            return;
        };
        let queue = Rc::clone(queue);
        cx.spawn(async move |_: WeakEntity<V>, cx: &mut AsyncApp| {
            loop {
                if let Err(error) = save(write).await {
                    messages.update(cx, |messages, cx| {
                        messages.push(failure, Some(error.to_string()), cx)
                    });
                }
                let next = queue.borrow_mut().next();
                match next {
                    Some(next) => write = next,
                    None => return,
                }
            }
        })
        .detach();
    }
}
