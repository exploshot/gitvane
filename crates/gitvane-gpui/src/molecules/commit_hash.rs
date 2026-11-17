use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, icon, pressable, text_tooltip};
use crate::copy;
use crate::element_ids::{
    DETAIL_HASH_COPIED_SELECTOR, detail_hash_copy_selector, detail_hash_reveal_selector,
};
use crate::model::short_oid;
use crate::theme;

pub type HashAction = Rc<dyn Fn(&str, &mut App)>;

pub struct CommitHash<'a> {
    pub sha: &'a str,
    pub explanation: Option<&'static str>,
    pub copied: bool,
    pub on_reveal: &'a HashAction,
    pub on_copy: &'a HashAction,
}

pub fn hash_copy_button(
    selector: SharedString,
    sha: &str,
    glyph: IconName,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    copy_button(selector, copy::hash_copy_tooltip(sha), glyph, on_click)
}

pub fn copy_button(
    selector: SharedString,
    tooltip: String,
    glyph: IconName,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .debug_selector({
                let selector = selector.clone();
                move || selector.to_string()
            })
            .child(icon(glyph, theme::palette().text_muted)),
        selector,
        true,
        on_click,
    )
    .tooltip(text_tooltip(tooltip))
}

pub fn commit_hash(props: &CommitHash) -> Div {
    let palette = theme::palette();
    let short = short_oid(props.sha);
    let reveal_selector = detail_hash_reveal_selector(props.sha);
    let copy_selector = detail_hash_copy_selector(props.sha);
    let reveal = {
        let action = Rc::clone(props.on_reveal);
        let sha = props.sha.to_owned();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| action(&sha, cx)
    };
    let copy_hash = {
        let action = Rc::clone(props.on_copy);
        let sha = props.sha.to_owned();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| action(&sha, cx)
    };
    let glyph = if props.copied { IconName::Check } else { IconName::Copy };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(theme::DETAIL_HASH_ROW_GAP_PX))
        .child(
            pressable(
                div()
                    .debug_selector({
                        let selector = reveal_selector.clone();
                        move || selector.clone()
                    })
                    .underline()
                    .text_decoration_1()
                    .text_color(rgb(palette.text_secondary))
                    .hover(|style| style.text_color(rgb(palette.text)))
                    .child(SharedString::from(short)),
                SharedString::from(reveal_selector),
                true,
                reveal,
            )
            .tooltip(text_tooltip(copy::hash_reveal_tooltip(props.explanation, props.sha))),
        )
        .child(hash_copy_button(SharedString::from(copy_selector), props.sha, glyph, copy_hash))
        .children(props.copied.then(|| {
            div()
                .debug_selector(|| DETAIL_HASH_COPIED_SELECTOR.to_owned())
                .text_color(rgb(palette.success))
                .child(copy::COMMIT_CARD_COPIED)
        }))
}
