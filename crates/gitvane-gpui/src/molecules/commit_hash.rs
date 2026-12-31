use crate::clipboard::copy_to_clipboard;
use crate::molecules::content_layout as layout;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, TooltipExt, icon, press, pressable};
use crate::copy;
use crate::element_ids::{detail_hash_copy_selector, detail_hash_reveal_selector};
use crate::model::short_oid;
use crate::theme;

pub type HashAction = Rc<dyn Fn(&str, &mut App)>;

pub struct CommitHash<'a> {
    pub sha: &'a str,
    pub explanation: Option<Caption>,
    pub on_reveal: &'a HashAction,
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
        press(on_click),
    )
    .hint(tooltip)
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
        let sha = props.sha.to_owned();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            copy_to_clipboard(sha.clone(), copy::COPIED_COMMIT_ID.as_str(), cx)
        }
    };
    layout::inline(px(theme::SPACE_4_PX))
        .flex_wrap()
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
                press(reveal),
            )
            .hint(copy::hash_reveal_tooltip(props.explanation.as_deref(), props.sha)),
        )
        .child(hash_copy_button(
            SharedString::from(copy_selector),
            props.sha,
            IconName::Copy,
            copy_hash,
        ))
}
