use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, ElementId, Entity, FocusHandle, IntoElement, MouseButton,
    RenderOnce, SharedString, Window, anchored, div, px, rgb,
};

use crate::atoms::{
    ButtonKind, ClickHandler, IconButtonKind, IconName, button, canvas_background, icon_button,
    press, secondary_button,
};
use crate::copy;
use crate::element_ids::{KEY_EQUALS, KEY_MINUS, KEY_PLUS};
use crate::model::{CanvasBounds, Point2, Rect, Viewport, ZOOM_STEP_FACTOR};
use crate::organisms::node_canvas::{local, measure_layer};
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_shell};
use crate::theme;

const HEADER_PX: f32 = 52.0;
const MIN_SIZE: Point2 = (640.0, 400.0);
const WINDOW_SHARE: f32 = 0.9;
const FIT_RANGE: Point2 = (0.5, 1.6);
const ZOOM_RANGE: Point2 = (0.2, 2.4);
const PERCENT: f32 = 100.0;

#[derive(IntoElement)]
pub struct FullSizeView {
    pub id: ElementId,
    pub inline: AnyElement,
    pub content: Rc<dyn Fn(f32) -> AnyElement>,
    pub size: Point2,
    pub title: SharedString,
    pub source: Option<SharedString>,
    pub opens_on_click: bool,
    pub open_on_mount: bool,
    pub inset_px: f32,
    pub on_close: Option<Rc<dyn Fn(&mut App)>>,
}

struct Opening {
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    panel: Point2,
    viewport: Viewport,
    content: Rect,
    drag: Option<Point2>,
}

impl Opening {
    fn new(size: Point2, window: &mut Window, cx: &mut App) -> Self {
        let available = window.viewport_size();
        let maximum = (
            f32::from(available.width) * WINDOW_SHARE,
            (f32::from(available.height) - theme::TITLEBAR_HEIGHT_PX) * WINDOW_SHARE,
        );
        let content = Rect::new(0.0, 0.0, size.0.max(1.0), size.1.max(1.0));
        let mut viewport = Viewport::new((maximum.0, (maximum.1 - HEADER_PX).max(0.0)));
        viewport.fit_between(content, FIT_RANGE);
        let padding = crate::model::FIT_PADDING_PX * 2.0;
        let panel = (
            (size.0 * viewport.scale + padding).max(MIN_SIZE.0).min(maximum.0),
            (size.1 * viewport.scale + padding + HEADER_PX).max(MIN_SIZE.1).min(maximum.1),
        );
        viewport.size = (panel.0, (panel.1 - HEADER_PX).max(0.0));
        viewport.fit_between(content, FIT_RANGE);
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        window.focus(&focus, cx);
        Self { focus, previous, panel, viewport, content, drag: None }
    }

    fn fit(&mut self) {
        self.viewport.fit_between(self.content, FIT_RANGE);
    }

    fn zoom_to(&mut self, scale: f32, at: Point2) {
        self.viewport.zoom_to(scale, at, ZOOM_RANGE);
    }

    fn zoom_by(&mut self, factor: f32, at: Point2) {
        self.viewport.zoom_at(factor, at, ZOOM_RANGE);
    }

    fn refit_if_changed(&mut self, size: Point2) {
        let content = Rect::new(0.0, 0.0, size.0.max(1.0), size.1.max(1.0));
        if content.width != self.content.width || content.height != self.content.height {
            self.content = content;
            self.fit();
        }
    }
}

#[derive(Default)]
struct Viewer {
    open: Option<Opening>,
    bounds: CanvasBounds,
}

fn change(state: &Entity<Viewer>, cx: &mut App, update: impl FnOnce(&mut Opening)) {
    state.update(cx, |viewer, cx| {
        if let Some(open) = &mut viewer.open {
            update(open);
            cx.notify();
        }
    });
}

fn close_viewer(
    state: &Entity<Viewer>,
    on_close: Option<&Rc<dyn Fn(&mut App)>>,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |viewer, cx| {
        match viewer.open.take().and_then(|open| open.previous) {
            Some(previous) => window.focus(&previous, cx),
            None => window.blur(cx),
        }
        cx.notify();
    });
    if let Some(on_close) = on_close {
        on_close(cx);
    }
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
        let state = window.use_keyed_state((self.id.clone(), "viewer"), cx, |window, cx| Viewer {
            open: self.open_on_mount.then(|| Opening::new(self.size, window, cx)),
            ..Viewer::default()
        });
        let open = state.clone();
        let size = self.size;
        let show = Rc::new(move |window: &mut Window, cx: &mut App| {
            open.update(cx, |viewer, cx| {
                viewer.open = Some(Opening::new(size, window, cx));
                cx.notify();
            });
        });
        let open_inline = show.clone();
        let expand: SharedString = format!("{}-expand", self.id).into();
        let inline = gpui_base::v_flex()
            .flex_1()
            .min_h_0()
            .id((self.id.clone(), "inline-frame"))
            .relative()
            .when(self.opens_on_click, |frame| {
                frame.cursor_pointer().on_click(move |_, window, cx| open_inline(window, cx))
            })
            .child(self.inline)
            .children((!self.open_on_mount).then(|| {
                corner_button(
                    expand,
                    IconName::Maximize2,
                    copy::FULL_SIZE_OPEN,
                    self.inset_px,
                    press(move |_, window, cx| {
                        cx.stop_propagation();
                        show(window, cx);
                    }),
                )
            }));
        state.update(cx, |viewer, _| {
            if let Some(open) = &mut viewer.open {
                open.refit_if_changed(size);
            }
        });
        let viewer = state.read(cx);
        let Some(open) = &viewer.open else {
            return inline.into_any_element();
        };
        let (panel, viewport, focus, bounds) =
            (open.panel, open.viewport, open.focus.clone(), viewer.bounds.clone());
        let [fit, reset, close, keyboard, wheel, pinch, down, drag, up] =
            std::array::from_fn(|_| state.clone());
        let on_close = self.on_close.clone();
        let close_on_close = on_close.clone();
        let centre = (viewport.size.0 / 2.0, viewport.size.1 / 2.0);
        let header = modal_bar()
            .h(px(HEADER_PX))
            .flex_none()
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(self.title))
            .child(
                div()
                    .w(px(theme::CANVAS_ZOOM_LABEL_WIDTH_PX))
                    .flex_none()
                    .child(copy::full_size_zoom(viewport.scale * PERCENT)),
            )
            .child(secondary_button(
                (self.id.clone(), "fit"),
                copy::FULL_SIZE_FIT,
                move |_, _, cx| change(&fit, cx, Opening::fit),
            ))
            .child(secondary_button(
                (self.id.clone(), "reset"),
                copy::FULL_SIZE_ACTUAL,
                move |_, _, cx| change(&reset, cx, |open| open.zoom_to(1.0, centre)),
            ))
            .child(button(
                ButtonKind::Secondary,
                (self.id.clone(), "copy"),
                copy::FULL_SIZE_COPY,
                self.source.and_then(|source| {
                    press(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()))
                    })
                }),
            ))
            .child(icon_button(
                format!("{}-close", self.id),
                IconName::X,
                copy::FULL_SIZE_CLOSE,
                IconButtonKind::Compact,
                press(move |_, w, cx| close_viewer(&close, close_on_close.as_ref(), w, cx)),
            ));
        let (wheel_bounds, pinch_bounds, down_bounds, drag_bounds) =
            (bounds.clone(), bounds.clone(), bounds.clone(), bounds.clone());
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(theme::palette().surface_sunken))
            .child(canvas_background())
            .child(
                div()
                    .absolute()
                    .left(px(viewport.pan.0))
                    .top(px(viewport.pan.1))
                    .child((self.content)(viewport.scale)),
            )
            .child(measure_layer(&bounds))
            .on_scroll(move |event, _, cx| {
                let delta = event.delta.pixel_delta(px(theme::CANVAS_WHEEL_LINE_PX));
                let modified = event.modifiers.secondary(cx);
                change(&wheel, cx, |open| {
                    if modified {
                        open.zoom_to(
                            open.viewport.scale
                                * (-f32::from(delta.y) * theme::CANVAS_WHEEL_ZOOM_PER_PX).exp(),
                            local(&wheel_bounds, event.position),
                        );
                    } else {
                        open.viewport.pan_by(f32::from(delta.x), f32::from(delta.y));
                    }
                });
                cx.stop_propagation();
            })
            .on_pinch(move |event, _, cx| {
                change(&pinch, cx, |open| {
                    open.zoom_to(
                        open.viewport.scale * (1.0 + event.delta),
                        local(&pinch_bounds, event.position),
                    )
                });
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                change(&down, cx, |open| open.drag = Some(local(&down_bounds, event.position)))
            })
            .on_mouse_move(move |event, _, cx| {
                drag.update(cx, |viewer, cx| {
                    let Some(open) = &mut viewer.open else { return };
                    let at = local(&drag_bounds, event.position);
                    if event.pressed_button == Some(MouseButton::Left) {
                        if let Some(previous) = open.drag.replace(at) {
                            open.viewport.pan_by(at.0 - previous.0, at.1 - previous.1);
                        }
                        cx.notify();
                    } else if open.drag.take().is_some() {
                        cx.notify();
                    }
                })
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                change(&up, cx, |open| open.drag = None)
            });
        let keys = state.clone();
        let overlay = div()
            .relative()
            .size_full()
            .on_key_down(move |event, _, cx| {
                let factor = match event.keystroke.key.as_str() {
                    KEY_PLUS | KEY_EQUALS => ZOOM_STEP_FACTOR,
                    KEY_MINUS => ZOOM_STEP_FACTOR.recip(),
                    _ => return,
                };
                change(&keys, cx, |open| open.zoom_by(factor, centre));
                cx.stop_propagation();
            })
            .child(modal_shell(
                &ModalShell {
                    selector: "full-size-view",
                    width_px: panel.0,
                    height_px: panel.1,
                    focus: &focus,
                },
                ModalSections { header, toolbar: div(), body, footer: div() },
                move |_, w, cx| close_viewer(&keyboard, on_close.as_ref(), w, cx),
            ));
        let available = window.viewport_size();
        gpui_base::v_flex()
            .flex_1()
            .min_h_0()
            .child(inline)
            .child(
                anchored().position(gpui::point(px(0.0), px(theme::TITLEBAR_HEIGHT_PX))).child(
                    div()
                        .w(available.width)
                        .h(available.height - px(theme::TITLEBAR_HEIGHT_PX))
                        .child(overlay),
                ),
            )
            .into_any_element()
    }
}
