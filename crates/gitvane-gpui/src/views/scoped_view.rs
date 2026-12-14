use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Render, WeakEntity, Window, div};

use crate::copy;

pub struct ScopeUnavailable;

pub type ScopedBuild<P> = fn(&P, &Window, &mut Context<P>) -> Result<AnyElement, ScopeUnavailable>;

pub struct ScopedView<P: 'static> {
    parent: WeakEntity<P>,
    build: ScopedBuild<P>,
}

impl<P: 'static> ScopedView<P> {
    pub fn new(parent: &Entity<P>, build: ScopedBuild<P>, cx: &mut Context<P>) -> Entity<Self> {
        cx.new(|scope| {
            scope.observe(parent, |_, _, scope| scope.notify()).detach();
            Self { parent: parent.downgrade(), build }
        })
    }
}

impl<P: 'static> Render for ScopedView<P> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let build = self.build;
        let built = self
            .parent
            .update(cx, |parent, parent_cx| build(parent, window, parent_cx))
            .map_err(|_| ScopeUnavailable)
            .and_then(|built| built);
        match built {
            Ok(element) => element,
            Err(ScopeUnavailable) => {
                div().child(copy::HISTORY_SCOPE_UNAVAILABLE).into_any_element()
            }
        }
    }
}
