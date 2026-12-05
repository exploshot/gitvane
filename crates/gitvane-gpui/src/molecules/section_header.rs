use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, FontWeight, MouseButton, Pixels, Point, SharedString, Stateful, Window,
    div, px, rgb,
};

use crate::atoms::{
    ClickHandler, IconButtonKind, IconName, IconSize, count_badge, icon_button, icon_sized, press,
    pressable,
};
use crate::element_ids::{section_action_selector, section_selector};
use crate::model::{RefSectionKind, SectionDrag};
use crate::molecules::DragPreview;
use crate::theme;

pub type SectionMove = Rc<dyn Fn(RefSectionKind, RefSectionKind, &mut App)>;
pub type SectionMenu = Rc<dyn Fn(Point<Pixels>, &mut App)>;

#[derive(Clone)]
pub struct SectionArrange {
    pub kind: RefSectionKind,
    pub on_move: SectionMove,
    pub on_menu: SectionMenu,
}

pub fn arrangeable_section(row: Stateful<Div>, arrange: SectionArrange) -> Stateful<Div> {
    let SectionArrange { kind, on_move, on_menu } = arrange;
    let label = SharedString::from(kind.title());
    row.on_drag(SectionDrag { kind }, move |_, _, _, cx| {
        cx.new(|_| DragPreview { label: label.clone() })
    })
    .drag_over::<SectionDrag>(|style, _, _, _| style.bg(theme::palette().accent_bg.rgba()))
    .on_drop::<SectionDrag>(move |dragged, _, cx| on_move(dragged.kind, kind, cx))
    .on_mouse_down(MouseButton::Right, move |event, _, cx| on_menu(event.position, cx))
}

pub struct SectionAction {
    pub icon: IconName,
    pub label: &'static str,
    pub on_click: ClickHandler,
}

pub fn section_header(
    prefix: &'static str,
    index: usize,
    title: &str,
    count: Option<SharedString>,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    action: Option<SectionAction>,
) -> Stateful<Div> {
    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let frame = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SECTION_HEADER_GAP_PX))
        .h(px(theme::SECTION_HEADER_HEIGHT_PX))
        .pl(px(theme::SECTION_HEADER_PADDING_LEFT_PX))
        .pr(px(theme::SECTION_HEADER_PADDING_RIGHT_PX))
        .child(icon_sized(chevron, IconSize::Branch, theme::palette().text_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(theme::SECTION_HEADER_TEXT_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(title.to_uppercase())),
        )
        .children(count.map(count_badge))
        .children(action.map(|action| {
            icon_button(
                section_action_selector(prefix, index),
                action.icon,
                action.label,
                IconButtonKind::Compact,
                press(move |event, window, cx| {
                    cx.stop_propagation();
                    (action.on_click)(event, window, cx)
                }),
            )
        }));
    pressable(frame, (prefix, index), press(on_toggle))
        .debug_selector(move || section_selector(prefix, index))
}
