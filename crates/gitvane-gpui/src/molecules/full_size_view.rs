use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ElementId, Entity, FocusHandle, IntoElement, RenderOnce, SharedString, Window,
    anchored, deferred, div, px, rgb,
};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button, press};
use crate::copy;
use crate::molecules::{FocusTrap, dismissable_overlay};
use crate::theme;
use gpui_base::v_flex;

#[derive(IntoElement)]
pub struct FullSizeView {
    pub id: ElementId,
    pub inline: AnyElement,
    pub content: Rc<dyn Fn() -> AnyElement>,
    pub opens_on_click: bool,
    pub inset_px: f32,
}

#[derive(Default)]
struct Viewer {
    open: Option<(FocusHandle, Option<FocusHandle>)>,
}

fn close_viewer(state: &Entity<Viewer>, window: &mut Window, cx: &mut App) {
    state.update(cx, |viewer, cx| {
        match viewer.open.take().and_then(|(_, previous)| previous) {
            Some(previous) => window.focus(&previous, cx),
            None => window.blur(cx),
        }
        cx.notify();
    });
    window.refresh();
}

fn corner_button(
    id: SharedString,
    icon: IconName,
    label: &'static str,
    inset_px: f32,
    on_click: Option<ClickHandler>,
) -> impl IntoElement {
    div().absolute().top(px(inset_px)).right(px(inset_px)).child(icon_button(
        id,
        icon,
        label,
        IconButtonKind::Compact,
        on_click,
    ))
}

impl RenderOnce for FullSizeView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = theme::palette();
        let state =
            window.use_keyed_state((self.id.clone(), "viewer"), cx, |_, _| Viewer::default());
        let open = state.clone();
        let show = Rc::new(move |window: &mut Window, cx: &mut App| {
            open.update(cx, |viewer, cx| {
                let handle = cx.focus_handle();
                let previous = window.focused(cx);
                window.focus(&handle, cx);
                viewer.open = Some((handle, previous));
                cx.notify();
            });
        });
        let open_inline = show.clone();
        let expand: SharedString = format!("{}-expand", self.id).into();
        let inline = div()
            .id((self.id.clone(), "inline-frame"))
            .relative()
            .when(self.opens_on_click, |frame| {
                frame.cursor_pointer().on_click(move |_, window, cx| open_inline(window, cx))
            })
            .child(self.inline)
            .child(corner_button(
                expand,
                IconName::Maximize2,
                copy::FULL_SIZE_OPEN,
                self.inset_px,
                press(move |_, window, cx| {
                    cx.stop_propagation();
                    show(window, cx);
                }),
            ));
        let Some((focus, _)) = state.read(cx).open.clone() else {
            return inline.into_any_element();
        };
        let viewport = window.viewport_size();
        let inset = px(theme::DIAGRAM_VIEWER_INSET_PX);
        let dismiss = state.clone();
        let keyboard = state.clone();
        let close_id: SharedString = format!("{}-close", self.id).into();
        let panel = v_flex()
            .relative()
            .w(viewport.width - inset * 2.0)
            .h(viewport.height - inset * 2.0)
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .rounded(px(theme::RADIUS_MD_PX))
            .child(div().flex_1().min_h_0().child((self.content)()))
            .child(corner_button(
                close_id,
                IconName::X,
                copy::FULL_SIZE_CLOSE,
                theme::DIAGRAM_EXPAND_ICON_INSET_PX,
                press(move |_, window, cx| close_viewer(&state, window, cx)),
            ));
        let overlay =
            dismissable_overlay(panel, move |_, window, cx| close_viewer(&dismiss, window, cx))
                .relative()
                .w(viewport.width)
                .h(viewport.height)
                .trap_focus(&focus)
                .on_escape(move |_, window, cx| close_viewer(&keyboard, window, cx));
        div()
            .child(inline)
            .child(
                deferred(anchored().position(Default::default()).snap_to_window().child(overlay))
                    .with_priority(theme::DIAGRAM_VIEWER_PRIORITY),
            )
            .into_any_element()
    }
}
