use gpui::prelude::*;
use gpui::{
    App, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent, Role, SharedString, Subscription,
    Window, anchored, deferred, div, px, rgb,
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
    dismissed: bool,
}

impl Holds {
    fn open(self, focused: bool) -> bool {
        let held = self.pinned || self.over_icon || self.over_card || focused;
        held && !self.dismissed
    }

    fn hover(&mut self, on_card: bool, hovered: bool) {
        match on_card {
            true => self.over_card = hovered,
            false => self.over_icon = hovered,
        }
        self.dismissed &= !hovered;
    }

    fn press(&mut self) {
        if self.pinned && !self.dismissed {
            self.dismiss();
        } else {
            self.pinned = true;
            self.dismissed = false;
        }
    }

    fn dismiss(&mut self) {
        self.pinned = false;
        self.over_card = false;
        self.dismissed = true;
    }
}

struct HintState {
    holds: Holds,
    focus: FocusHandle,
    _left: Subscription,
}

#[derive(IntoElement)]
pub struct InfoHint {
    id: SharedString,
    title: &'static str,
    paragraphs: &'static [&'static str],
}

pub fn info_hint(
    id: impl Into<SharedString>,
    title: &'static str,
    paragraphs: &'static [&'static str],
) -> InfoHint {
    InfoHint { id: id.into(), title, paragraphs }
}

impl RenderOnce for InfoHint {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let state = window.use_keyed_state(ElementId::from(id.clone()), cx, |window, cx| {
            let focus = cx.focus_handle().tab_stop(true);
            let left = cx.on_blur(&focus, window, |state: &mut HintState, _, cx| {
                state.holds = Holds::default();
                cx.notify();
            });
            HintState { holds: Holds::default(), focus, _left: left }
        });
        let (holds, focus) = (state.read(cx).holds, state.read(cx).focus.clone());
        let open = holds.open(focus.is_focused(window));
        let change = move |cx: &mut App, apply: &dyn Fn(&mut Holds)| {
            state.update(cx, |state, cx| {
                apply(&mut state.holds);
                cx.notify();
            })
        };
        let (on_press, on_hover, on_escape) = (change.clone(), change.clone(), change.clone());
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
            .on_hover(move |hovered, _, cx| on_hover(cx, &|holds| holds.hover(false, *hovered)))
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE && open {
                    on_escape(cx, &Holds::dismiss);
                    cx.stop_propagation();
                }
            });
        let trigger = named(trigger, Role::Button, self.title)
            .aria_description(SharedString::from(self.paragraphs.join(" ")));
        div().relative().flex_none().child(trigger).children(open.then(|| {
            let (on_hover, on_out) = (change.clone(), change);
            let selector = card_id.to_string();
            let card = div()
                .id(card_id)
                .debug_selector(move || selector)
                .occlude()
                .pt(px(theme::SPACE_4_PX))
                .on_hover(move |hovered, _, cx| on_hover(cx, &|holds| holds.hover(true, *hovered)))
                .on_mouse_down_out(move |_, _, cx| {
                    on_out(cx, &|holds| {
                        if !holds.over_icon {
                            holds.dismiss();
                        }
                    })
                })
                .child(card_body(self.title, self.paragraphs));
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .child(deferred(anchored().child(card)).with_priority(theme::INFO_CARD_PRIORITY))
        }))
    }
}

fn card_body(title: &'static str, paragraphs: &'static [&'static str]) -> Div {
    let palette = theme::palette();
    opaque_surface(SurfaceVariant::Island)
        .w(px(theme::INFO_CARD_WIDTH_PX))
        .p(px(theme::SPACE_12_PX))
        .gap(px(theme::SPACE_8_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
        .text_color(rgb(palette.text))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .children(paragraphs.iter().map(|paragraph| div().child(*paragraph)))
}
