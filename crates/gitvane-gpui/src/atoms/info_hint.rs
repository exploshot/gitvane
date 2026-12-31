use gpui::prelude::*;
use gpui::{
    App, Div, ElementId, FocusHandle, FontWeight, HoverListenerMode, KeyDownEvent, Role,
    SharedString, Subscription, Window, anchored, deferred, div, px, rgb,
};

use crate::atoms::{
    IconName, IconSize, SurfaceVariant, icon_sized, named, opaque_surface, press, pressable,
    tab_reachable,
};
use crate::element_ids::{KEY_ESCAPE, info_card_id};
use crate::theme;

#[derive(Clone, Copy, Default)]
struct Holds {
    over_icon: bool,
    over_card: bool,
    pinned: bool,
    open: bool,
}

impl Holds {
    fn hover(&mut self, on_card: bool, hovered: bool, focused: bool) {
        match on_card {
            true => self.over_card = hovered,
            false => self.over_icon = hovered,
        }
        let held = self.pinned || self.over_icon || self.over_card || focused;
        self.open = hovered || self.open && held;
    }

    fn press(&mut self) {
        self.pinned = !self.pinned;
        self.open = self.pinned;
    }

    fn dismiss(&mut self) {
        self.over_card = false;
        self.pinned = false;
        self.open = false;
    }
}

struct HintState {
    holds: Holds,
    focus: FocusHandle,
    _focus_changes: [Subscription; 2],
}

#[derive(IntoElement)]
pub struct InfoHint {
    id: SharedString,
    title: SharedString,
    paragraphs: Vec<SharedString>,
    note: Option<SharedString>,
}

impl InfoHint {
    pub fn noted(mut self, note: Option<SharedString>) -> Self {
        self.note = note;
        self
    }
}

pub fn info_hint<L: Copy + Into<SharedString>>(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    paragraphs: &'static [L],
) -> InfoHint {
    let paragraphs = paragraphs.iter().map(|paragraph| (*paragraph).into()).collect();
    InfoHint { id: id.into(), title: title.into(), paragraphs, note: None }
}

impl RenderOnce for InfoHint {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let state = window.use_keyed_state(ElementId::from(id.clone()), cx, |window, cx| {
            let focus = cx.focus_handle().tab_stop(true);
            let entered = cx.on_focus(&focus, window, |state: &mut HintState, _, cx| {
                state.holds.open = true;
                cx.notify();
            });
            let left = cx.on_blur(&focus, window, |state: &mut HintState, _, cx| {
                state.holds = Holds::default();
                cx.notify();
            });
            HintState { holds: Holds::default(), focus, _focus_changes: [entered, left] }
        });
        let (open, focus) = (state.read(cx).holds.open, state.read(cx).focus.clone());
        let change = move |cx: &mut App, apply: &dyn Fn(&mut Holds)| {
            state.update(cx, |state, cx| {
                apply(&mut state.holds);
                cx.notify();
            })
        };
        let (on_press, on_hover, on_escape) = (change.clone(), change.clone(), change.clone());
        let (icon_focus, card_focus) = (focus.clone(), focus.clone());
        let body = div()
            .flex_none()
            .p(px(theme::SPACE_HAIRLINE_PX))
            .rounded(px(theme::RADIUS_SM_PX))
            .child(icon_sized(IconName::Info, IconSize::Tiny, theme::palette().text_muted));
        let press = press(move |_, _, cx| on_press(cx, &Holds::press));
        let (selector, card_id) = (id.clone(), info_card_id(&id));
        let trigger = tab_reachable(pressable(body, id, press))
            .track_focus(&focus)
            .debug_selector(move || selector.to_string())
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |hovered, window, cx| {
                let focused = icon_focus.is_focused(window);
                on_hover(cx, &|holds| holds.hover(false, *hovered, focused))
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE && open {
                    on_escape(cx, &Holds::dismiss);
                    cx.stop_propagation();
                }
            });
        let trigger =
            named(trigger, Role::Button, self.title.clone()).aria_description(SharedString::from(
                self.paragraphs
                    .iter()
                    .map(SharedString::as_str)
                    .chain(self.note.as_deref())
                    .collect::<Vec<_>>()
                    .join(" "),
            ));
        div().relative().flex_none().child(trigger).children(open.then(|| {
            let (on_hover, on_out) = (change.clone(), change);
            let selector = card_id.to_string();
            let card = div()
                .id(card_id)
                .debug_selector(move || selector)
                .occlude()
                .pt(px(theme::SPACE_4_PX))
                .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                .on_hover(move |hovered, window, cx| {
                    let focused = card_focus.is_focused(window);
                    on_hover(cx, &|holds| holds.hover(true, *hovered, focused))
                })
                .on_mouse_down_out(move |_, _, cx| {
                    on_out(cx, &|holds| {
                        if !holds.over_icon {
                            holds.dismiss();
                        }
                    })
                })
                .child(card_body(self.title.clone(), self.paragraphs.clone(), self.note.clone()));
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .child(deferred(anchored().child(card)).with_priority(theme::INFO_CARD_PRIORITY))
        }))
    }
}

fn card_body(
    title: SharedString,
    paragraphs: Vec<SharedString>,
    note: Option<SharedString>,
) -> Div {
    let palette = theme::palette();
    opaque_surface(SurfaceVariant::Island)
        .w(px(theme::INFO_CARD_WIDTH_PX))
        .p(px(theme::SPACE_12_PX))
        .gap(px(theme::SPACE_8_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
        .text_color(rgb(palette.text))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .children(paragraphs.into_iter().map(|paragraph| div().child(paragraph)))
        .children(note.map(|note| div().child(note)))
}
