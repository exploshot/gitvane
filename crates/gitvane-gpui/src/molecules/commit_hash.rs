use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{IconName, icon, pressable, text_tooltip};
use crate::copy;
use crate::element_ids::{
    DETAIL_HASH_COPIED_SELECTOR, detail_hash_copy_selector, detail_hash_reveal_selector,
};
use crate::theme;

pub type HashAction = Rc<dyn Fn(&str, &mut App)>;

pub struct CommitHash<'a> {
    pub sha: &'a str,
    pub explanation: Option<&'static str>,
    pub copied: bool,
    pub on_reveal: &'a HashAction,
    pub on_copy: &'a HashAction,
}

pub fn commit_hash(props: &CommitHash) -> Div {
    let palette = theme::palette();
    let short: String = props.sha.chars().take(theme::SHORT_SHA_LEN).collect();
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
        .child(
            pressable(
                div()
                    .debug_selector({
                        let selector = copy_selector.clone();
                        move || selector.clone()
                    })
                    .child(icon(glyph, palette.text_muted)),
                SharedString::from(copy_selector),
                true,
                copy_hash,
            )
            .tooltip(text_tooltip(copy::hash_copy_tooltip(props.sha))),
        )
        .children(props.copied.then(|| {
            div()
                .debug_selector(|| DETAIL_HASH_COPIED_SELECTOR.to_owned())
                .text_color(rgb(palette.success))
                .child(copy::HASH_COPIED)
        }))
}
