use gpui::prelude::*;
use gpui::{AnyElement, Context, Empty, Entity, Render, WeakEntity, Window};

pub type ScopedBuild<P> = fn(&P, &Window, &mut Context<P>) -> AnyElement;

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
        match self.parent.update(cx, |parent, parent_cx| build(parent, window, parent_cx)) {
            Ok(element) => element,
            Err(_) => Empty.into_any_element(),
        }
    }
}
