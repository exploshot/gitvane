use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, KeyDownEvent, SharedString, Stateful, Window, div, px, rgb,
};
use gpui_base::v_flex;
use std::rc::Rc;

use crate::atoms::{
    ActionHandler, ClickHandler, IconButtonKind, IconName, ScrollRegion, action_press,
    dialog_actions, dialog_panel, icon_button, section_title, text_input,
};
use crate::element_ids::{FORM_DIALOG_BODY_ID, SCRIM_MODAL_FOCUS_ID};
use crate::molecules::{
    DialogFocus, FocusTrap, backdrop, dismissable_overlay, empty_state, window_layer,
};
use crate::theme;

pub fn modal_frame(content: Div) -> Div {
    modal_frame_sized(content, theme::CONFIRM_MODAL_WIDTH_PX)
}

pub fn scrim_modal(content: Div) -> AnyElement {
    window_layer(TrappedCard(content), theme::MODAL_SHELL_PRIORITY)
}

#[derive(IntoElement)]
struct TrappedCard(Div);

impl RenderOnce for TrappedCard {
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
        modal_frame(self.0).trap_focus(&focus.read(cx).trap)
    }
}

pub fn trapped_modal(content: Div, focus: &FocusHandle) -> AnyElement {
    window_layer(modal_frame(content).trap_focus(focus), theme::MODAL_SHELL_PRIORITY)
}

pub fn modal_frame_sized(content: Div, width_px: f32) -> Div {
    backdrop().child(v_flex().w(px(width_px)).max_w_full().max_h_full().child(content))
}

pub struct ModalShell<'a> {
    pub selector: &'static str,
    pub width_px: f32,
    pub height_px: f32,
    pub focus: &'a FocusHandle,
}

pub struct ModalSections {
    pub header: Div,
    pub toolbar: Div,
    pub body: Div,
    pub footer: Div,
}

pub fn modal_shell(
    shell: &ModalShell<'_>,
    sections: ModalSections,
    on_escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let selector = shell.selector;
    let panel = modal_panel(shell.height_px)
        .debug_selector(move || selector.to_owned())
        .child(sections.header)
        .child(sections.toolbar)
        .child(sections.body)
        .child(sections.footer);
    window_layer(
        modal_frame_sized(panel, shell.width_px).trap_focus(shell.focus).on_escape(on_escape),
        theme::MODAL_SHELL_PRIORITY,
    )
}

pub struct TitleClose<A> {
    pub title: SharedString,
    pub id: &'static str,
    pub label: &'static str,
    pub action: A,
}

pub fn closing_shell<A: Clone + 'static, B: IntoElement>(
    shell: &ModalShell<'_>,
    close: TitleClose<A>,
    badges: impl IntoIterator<Item = B>,
    [toolbar, body, footer]: [Div; 3],
    on_action: &ActionHandler<A>,
) -> AnyElement {
    let TitleClose { title, id, label, action } = close;
    let on_close = action_press(on_action, action.clone());
    let header = modal_title_bar(title, badges, id, label, on_close);
    let escape = Rc::clone(on_action);
    modal_shell(shell, ModalSections { header, toolbar, body, footer }, move |_, _, cx| {
        escape(action.clone(), cx)
    })
}

pub fn page_modal(content: AnyElement, focus: &FocusHandle) -> AnyElement {
    let panel = modal_panel(theme::PAGE_MODAL_HEIGHT_PX).max_h_full().child(content);
    let frame = modal_frame_sized(panel, theme::PAGE_MODAL_WIDTH_PX).trap_focus(focus);
    window_layer(frame, theme::MODAL_SHELL_PRIORITY)
}

fn modal_panel(height_px: f32) -> Div {
    let palette = theme::palette();
    v_flex()
        .h(px(height_px))
        .min_h_0()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_LG_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
}

pub struct FormDialog<T = &'static str> {
    pub selector: &'static str,
    pub title: T,
    pub body: Div,
    pub cancel: Stateful<Div>,
    pub submit: Stateful<Div>,
}

pub fn form_dialog<A: Clone + 'static>(
    dialog: FormDialog,
    focus: &FocusHandle,
    on_action: &ActionHandler<A>,
    close: A,
) -> AnyElement {
    let panel = form_panel(dialog, theme::FORM_DIALOG_WIDTH_PX);
    let (dismiss, dismissed) = (Rc::clone(on_action), close.clone());
    let escape = Rc::clone(on_action);
    window_layer(
        dismissable_overlay(panel, move |_, _, cx| dismiss(dismissed.clone(), cx))
            .trap_focus(focus)
            .on_escape(move |_, _, cx| escape(close.clone(), cx)),
        theme::MODAL_SHELL_PRIORITY,
    )
}

pub fn held_form_dialog<T: Into<SharedString>, A: Clone + 'static>(
    dialog: FormDialog<T>,
    width_px: f32,
    focus: &FocusHandle,
    on_action: &ActionHandler<A>,
    close: A,
) -> AnyElement {
    let panel = form_panel(dialog, width_px);
    let escape = Rc::clone(on_action);
    window_layer(
        modal_frame_sized(panel, width_px)
            .trap_focus(focus)
            .on_escape(move |_, _, cx| escape(close.clone(), cx)),
        theme::MODAL_SHELL_PRIORITY,
    )
}

fn form_panel<T: Into<SharedString>>(dialog: FormDialog<T>, width_px: f32) -> Div {
    let selector = dialog.selector;
    dialog_panel(theme::palette().border)
        .debug_selector(move || selector.to_owned())
        .w(px(width_px))
        .max_h_full()
        .overflow_hidden()
        .child(section_title(dialog.title))
        .child(
            dialog
                .body
                .gap_3()
                .min_h_0()
                .max_h(px(theme::FORM_DIALOG_BODY_MAX_HEIGHT_PX))
                .scroll_y_fit(FORM_DIALOG_BODY_ID),
        )
        .child(dialog_actions(dialog.cancel, dialog.submit))
}

pub fn modal_bar() -> Div {
    layout::inline(layout::NORMAL)
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
}

pub fn modal_title_bar(
    title: impl Into<SharedString>,
    badges: impl IntoIterator<Item = impl IntoElement>,
    close_id: &'static str,
    close_label: &'static str,
    on_close: Option<ClickHandler>,
) -> Div {
    modal_bar()
        .child(section_title(title))
        .children(badges)
        .child(div().flex_1())
        .child(icon_button(close_id, IconName::X, close_label, IconButtonKind::Chrome, on_close))
}

pub fn modal_find_bar(
    id: &'static str,
    query: &str,
    placeholder: &'static str,
    on_edit: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Div {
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

pub fn hint_footer(status: impl IntoIterator<Item = impl IntoElement>, hint: &'static str) -> Div {
    modal_footer().children(status).child(div().flex_1()).child(hint)
}
