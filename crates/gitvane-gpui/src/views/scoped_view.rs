use gpui::prelude::*;
use gpui::{AnyElement, Context, Empty, Entity, Render, WeakEntity, Window};
use shared_errors::Error;

use crate::copy::HISTORY_SCOPE_DETACHED;
use crate::messages::MessageCentre;

pub type ScopedBuild<P> = fn(&mut P, &Window, &mut Context<P>) -> Option<AnyElement>;

pub struct ScopedView<P: 'static> {
    parent: WeakEntity<P>,
    messages: Entity<MessageCentre>,
    build: ScopedBuild<P>,
    reported: bool,
}

impl<P: 'static> ScopedView<P> {
    pub fn new(
        parent: &Entity<P>,
        messages: &Entity<MessageCentre>,
        build: ScopedBuild<P>,
        cx: &mut Context<P>,
    ) -> Entity<Self> {
        Self::observing(parent, messages, build, |_, _| true, cx)
    }

    pub fn probed<Q: PartialEq + 'static>(
        parent: &Entity<P>,
        messages: &Entity<MessageCentre>,
        build: ScopedBuild<P>,
        changed: fn(&P) -> Q,
        cx: &mut Context<P>,
    ) -> Entity<Self> {
        let mut seen = None;
        Self::observing(
            parent,
            messages,
            build,
            move |parent, scope| {
                let current = changed(parent.read(scope));
                if seen.as_ref() == Some(&current) {
                    return false;
                }
                seen = Some(current);
                true
            },
            cx,
        )
    }

    fn observing(
        parent: &Entity<P>,
        messages: &Entity<MessageCentre>,
        build: ScopedBuild<P>,
        mut notifies: impl FnMut(&Entity<P>, &mut Context<Self>) -> bool + 'static,
        cx: &mut Context<P>,
    ) -> Entity<Self> {
        cx.new(|scope| {
            scope
                .observe(parent, move |_, parent, scope| {
                    if notifies(&parent, scope) {
                        scope.notify();
                    }
                })
                .detach();
            Self { parent: parent.downgrade(), messages: messages.clone(), build, reported: false }
        })
    }
}

impl<P: 'static> Render for ScopedView<P> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let build = self.build;
        let built = self
            .parent
            .update(cx, |parent, parent_cx| build(parent, window, parent_cx))
            .ok()
            .flatten();
        match built {
            Some(element) => {
                self.reported = false;
                element
            }
            None => {
                if !self.reported {
                    self.reported = true;
                    let messages = self.messages.clone();
                    cx.defer(move |cx| {
                        messages.update(cx, |messages, cx| {
                            messages.push_error(
                                HISTORY_SCOPE_DETACHED,
                                &Error::HistoryScopeDetached,
                                cx,
                            )
                        })
                    });
                }
                Empty.into_any_element()
            }
        }
    }
}
