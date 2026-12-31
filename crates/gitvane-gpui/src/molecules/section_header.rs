use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;
use texts::Caption;

use gpui::{
    App, ClickEvent, Div, FontWeight, MouseButton, Pixels, Point, SharedString, Stateful, Window,
    px, rgb,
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
    pub label: Caption,
    pub on_click: ClickHandler,
}

pub fn section_header(
    prefix: &'static str,
    index: usize,
    title: impl AsRef<str>,
    count: Option<SharedString>,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    action: Option<SectionAction>,
) -> Stateful<Div> {
    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let frame = layout::inline(px(theme::SPACE_6_PX))
        .flex_none()
        .h(px(theme::sized(theme::TABLE_HEADER_H_PX)))
        .pl(px(theme::SPACE_8_PX))
        .pr(px(theme::SPACE_4_PX))
        .child(icon_sized(chevron, IconSize::Branch, theme::palette().text_muted))
        .child(
            layout::flexible()
                .truncate()
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(title.as_ref().to_uppercase())),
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
