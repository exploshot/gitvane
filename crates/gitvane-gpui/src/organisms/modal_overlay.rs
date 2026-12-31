use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, KeyDownEvent, MouseDownEvent, SharedString, Stateful,
    Window, div, px, rgb,
};
use gpui_base::v_flex;
use std::rc::Rc;
use texts::Caption;

use crate::atoms::{
    ActionHandler, ClickHandler, IconButtonKind, IconName, ScrollRegion, action_click,
    action_press, dialog_actions, dialog_panel, icon_button, secondary_button, section_title,
    text_input,
};
use crate::element_ids::{FORM_DIALOG_BODY_ID, SCRIM_MODAL_FOCUS_ID};
use crate::molecules::{
    DialogFocus, FocusTrap, backdrop, dismissable_overlay, empty_state, window_layer,
};
use crate::theme;

type KeyHandler = Box<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;
type OutsideHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
type FrameStep = Box<dyn FnOnce(Div) -> Div>;

enum Trapping {
    Own,
    Held(FocusHandle),
    Untrapped,
}

pub struct Modal {
    given: Option<AnyElement>,
    selector: Option<&'static str>,
    trapping: Trapping,
    width_px: f32,
    height_px: Option<f32>,
    priority: usize,
    title: Option<SharedString>,
    extras: Vec<AnyElement>,
    close: Option<(&'static str, &'static str, Option<ClickHandler>)>,
    header: Option<Div>,
    toolbar: Vec<Div>,
    body: Option<Div>,
    footer: Option<Div>,
    actions: Option<[Stateful<Div>; 2]>,
    escape: Option<KeyHandler>,
    outside: Option<OutsideHandler>,
    frame: Vec<FrameStep>,
}

pub fn modal(selector: &'static str, focus: &FocusHandle) -> Modal {
    let mut modal = Modal::new(Trapping::Held(focus.clone()), theme::FORM_DIALOG_WIDTH_PX);
    modal.selector = Some(selector);
    modal
}

pub fn modal_around(panel: impl IntoElement) -> Modal {
    let mut modal = Modal::new(Trapping::Own, theme::CONFIRM_MODAL_WIDTH_PX);
    modal.given = Some(panel.into_any_element());
    modal
}

impl Modal {
    fn new(trapping: Trapping, width_px: f32) -> Self {
        Self {
            given: None,
            selector: None,
            trapping,
            width_px,
            height_px: None,
            priority: theme::MODAL_SHELL_PRIORITY,
            title: None,
            extras: Vec::new(),
            close: None,
            header: None,
            toolbar: Vec::new(),
            body: None,
            footer: None,
            actions: None,
            escape: None,
            outside: None,
            frame: Vec::new(),
        }
    }

    pub fn width(mut self, width_px: f32) -> Self {
        self.width_px = width_px;
        self
    }

    pub fn size(mut self, width_px: f32, height_px: f32) -> Self {
        self.height_px = Some(height_px);
        self.width(width_px)
    }

    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.trapping = Trapping::Held(focus.clone());
        self
    }

    pub fn untrapped(mut self) -> Self {
        self.trapping = Trapping::Untrapped;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn header_extra(mut self, extras: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.extras.extend(extras.into_iter().map(IntoElement::into_any_element));
        self
    }

    pub fn close<A: Clone + 'static>(
        mut self,
        on_action: &ActionHandler<A>,
        [id, label]: [&'static str; 2],
        action: A,
    ) -> Self {
        self.close = Some((id, label, action_press(on_action, action.clone())));
        self.escape(on_action, action)
    }

    pub fn header(mut self, header: Div) -> Self {
        self.header = Some(header);
        self
    }

    pub fn toolbar(mut self, toolbar: Div) -> Self {
        self.toolbar.push(toolbar);
        self
    }

    pub fn body(mut self, body: Div) -> Self {
        self.body = Some(body);
        self
    }

    pub fn footer(mut self, footer: Div) -> Self {
        self.footer = Some(footer);
        self
    }

    pub fn actions(mut self, cancel: Stateful<Div>, submit: Stateful<Div>) -> Self {
        self.actions = Some([cancel, submit]);
        self
    }

    pub fn escape<A: Clone + 'static>(self, on_action: &ActionHandler<A>, action: A) -> Self {
        let handler = Rc::clone(on_action);
        self.on_escape(move |_, _, cx| handler(action.clone(), cx))
    }

    pub fn on_escape(
        mut self,
        escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.escape = Some(Box::new(escape));
        self
    }

    pub fn dismiss_outside(
        mut self,
        outside: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.outside = Some(Box::new(outside));
        self
    }

    pub fn cancel_with<A: Clone + 'static>(self, on_action: &ActionHandler<A>, action: A) -> Self {
        let handler = Rc::clone(on_action);
        let outside = action.clone();
        self.dismiss_outside(move |_, _, cx| handler(outside.clone(), cx)).escape(on_action, action)
    }

    pub fn cancel<A: Clone + 'static>(
        self,
        on_action: &ActionHandler<A>,
        [id, label]: [&'static str; 2],
        action: A,
        submit: Stateful<Div>,
    ) -> Self {
        let cancel = secondary_button(id, label, action_click(on_action, action.clone()));
        self.actions(cancel, submit).cancel_with(on_action, action)
    }

    pub fn held(mut self) -> Self {
        self.outside = None;
        self
    }

    pub fn frame(mut self, step: impl FnOnce(Div) -> Div + 'static) -> Self {
        self.frame.push(Box::new(step));
        self
    }

    pub fn show(mut self) -> AnyElement {
        let trapping = std::mem::replace(&mut self.trapping, Trapping::Untrapped);
        let steps = std::mem::take(&mut self.frame);
        let (escape, outside) = (self.escape.take(), self.outside.take());
        let (width_px, priority) = (self.width_px, self.priority);
        let panel = match (self.given.take(), self.height_px) {
            (Some(panel), _) => panel,
            (None, Some(height_px)) => self.shell(height_px),
            (None, None) => self.card(),
        };
        let frame = match outside {
            Some(outside) => dismissable_overlay(panel, outside),
            None => {
                backdrop().child(v_flex().w(px(width_px)).max_w_full().max_h_full().child(panel))
            }
        };
        let frame = match &trapping {
            Trapping::Held(focus) => frame.trap_focus(focus),
            Trapping::Own | Trapping::Untrapped => frame,
        };
        let frame = match escape {
            Some(escape) => frame.on_escape(escape),
            None => frame,
        };
        let frame = steps.into_iter().fold(frame, |frame, step| step(frame));
        match trapping {
            Trapping::Own => window_layer(AutoTrap(frame), priority),
            Trapping::Held(_) | Trapping::Untrapped => window_layer(frame, priority),
        }
    }

    fn shell(self, height_px: f32) -> AnyElement {
        let close = self.close;
        let bar = self.title.map(|title| {
            modal_bar().flex_none().child(section_title(title)).children(self.extras).when_some(
                close,
                |bar, (id, label, on_close)| {
                    let kind = IconButtonKind::Chrome;
                    bar.child(div().flex_1()).child(icon_button(
                        id,
                        IconName::X,
                        label,
                        kind,
                        on_close,
                    ))
                },
            )
        });
        let actions = self
            .actions
            .map(|[cancel, submit]| modal_bar().justify_end().child(cancel).child(submit));
        let palette = theme::palette();
        v_flex()
            .h(px(height_px))
            .max_h_full()
            .min_h_0()
            .overflow_hidden()
            .rounded(px(theme::RADIUS_LG_PX))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .when_some(self.selector, |panel, selector| {
                panel.debug_selector(move || selector.to_owned())
            })
            .children(self.header.or(bar))
            .children(self.toolbar)
            .children(self.body)
            .children(self.footer.or(actions))
            .into_any_element()
    }

    fn card(self) -> AnyElement {
        let body = self.body.map(|body| {
            body.gap_3()
                .min_h_0()
                .max_h(px(theme::FORM_DIALOG_BODY_MAX_HEIGHT_PX))
                .scroll_y_fit(FORM_DIALOG_BODY_ID)
        });
        dialog_panel(theme::palette().border)
            .when_some(self.selector, |panel, selector| {
                panel.debug_selector(move || selector.to_owned())
            })
            .w(px(self.width_px))
            .max_h_full()
            .overflow_hidden()
            .children(self.title.map(section_title))
            .children(body)
            .children(self.actions.map(|[cancel, submit]| dialog_actions(cancel, submit)))
            .into_any_element()
    }
}

#[derive(IntoElement)]
struct AutoTrap(Div);

impl RenderOnce for AutoTrap {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window.use_keyed_state(SCRIM_MODAL_FOCUS_ID, cx, |window, cx| {
            let mut focus = DialogFocus::new(cx);
            focus.follow(true, window, cx);
            cx.on_release_in(window, |focus: &mut DialogFocus, window, cx| {
                focus.follow(false, window, cx);
            })
            .detach();
            focus
        });
        self.0.trap_focus(&focus.read(cx).trap)
    }
}

pub fn modal_bar() -> Div {
    layout::inline(layout::NORMAL)
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
}

pub fn modal_find_bar(
    id: &'static str,
    query: &str,
    placeholder: impl Into<Caption>,
    on_edit: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Div {
    let placeholder: Caption = placeholder.into();
    modal_bar().child(div().w(px(theme::CHECK_LOG_FIND_WIDTH_PX)).flex_none().child(text_input(
        id,
        query,
        placeholder,
        on_edit,
    )))
}

pub fn modal_empty(line: impl Into<SharedString>, selector: &'static str) -> Div {
    v_flex().flex_1().min_h_0().p_3().child(empty_state(line, None, selector))
}

pub fn modal_footer() -> Div {
    let palette = theme::palette();
    layout::inline(layout::LOOSE)
        .px_3()
        .py_1()
        .border_t_1()
        .border_color(rgb(palette.border))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .text_color(rgb(palette.text_faint))
}

pub fn hint_footer(
    status: impl IntoIterator<Item = impl IntoElement>,
    hint: impl Into<Caption>,
) -> Div {
    let hint: Caption = hint.into();
    modal_footer().children(status).child(div().flex_1()).child(hint)
}
