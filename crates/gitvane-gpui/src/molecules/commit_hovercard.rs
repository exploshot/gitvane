use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{HoverHandler, IconName, avatar, icon, pressable, ref_chip};
use crate::copy;
use crate::element_ids::{
    COMMIT_CARD_BODY_ID, COMMIT_CARD_ID, COMMIT_CARD_PIN_SELECTOR, COMMIT_CARD_ROOT_SELECTOR,
    COMMIT_CARD_SELECTOR, COMMIT_CARD_STATUS_SELECTOR, commit_card_copy_selector,
    commit_card_ref_selector,
};
use crate::model::CommitCardView;
use crate::molecules::HashAction;
use crate::theme;

pub struct CommitHovercard<'a> {
    pub card: &'a CommitCardView,
    pub pinned: bool,
    pub copied: bool,
    pub on_copy: &'a HashAction,
    pub on_hover: HoverHandler,
}

fn field(label: &'static str) -> Div {
    div().flex().flex_col().gap(px(theme::COMMIT_CARD_FIELD_GAP_PX)).child(
        div()
            .text_size(px(theme::COMMIT_CARD_LABEL_TEXT_PX))
            .text_color(rgb(theme::palette().text_muted))
            .child(label),
    )
}

fn person(name: &SharedString, email: &SharedString) -> Div {
    let palette = theme::palette();
    div()
        .min_w_0()
        .child(div().child(name.clone()))
        .child(div().text_color(rgb(palette.text_muted)).child(email.clone()))
}

fn copy_target(text: &str, on_copy: &HashAction) -> impl IntoElement {
    let selector = commit_card_copy_selector(text);
    let action = std::rc::Rc::clone(on_copy);
    let target = text.to_owned();
    pressable(
        div()
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .child(icon(IconName::Copy, theme::palette().text_muted)),
        SharedString::from(selector),
        true,
        move |_, _, cx| action(&target, cx),
    )
}

fn oid_line(sha: &str, on_copy: &HashAction) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .child(div().min_w_0().child(SharedString::from(sha.to_owned())))
        .child(copy_target(sha, on_copy))
}

fn parents(card: &CommitCardView, on_copy: &HashAction) -> Div {
    let palette = theme::palette();
    let lines = if card.parents.is_empty() {
        div().text_color(rgb(palette.text_secondary)).child(copy::COMMIT_CARD_ROOT)
    } else {
        div()
            .flex()
            .flex_col()
            .children(card.parents.iter().map(|parent| oid_line(parent, on_copy)))
    };
    field(copy::COMMIT_CARD_PARENTS).child(lines)
}

fn refs(card: &CommitCardView, on_copy: &HashAction) -> Option<Div> {
    (!card.refs.is_empty()).then(|| {
        field(copy::COMMIT_CARD_REFS).child(
            div().flex().flex_wrap().gap(px(theme::COMMIT_CARD_CHIP_GAP_PX)).children(
                card.refs.iter().map(|entry| {
                    let action = std::rc::Rc::clone(on_copy);
                    let target = entry.id.clone();
                    let selector = commit_card_ref_selector(&entry.id);
                    pressable(
                        div()
                            .debug_selector({
                                let selector = selector.clone();
                                move || selector.clone()
                            })
                            .child(ref_chip(
                                SharedString::from(entry.chip_label()),
                                entry.tone,
                                entry.kind,
                            )),
                        SharedString::from(selector),
                        true,
                        move |_, _, cx| action(&target, cx),
                    )
                }),
            ),
        )
    })
}

pub fn commit_hovercard(props: CommitHovercard) -> impl IntoElement {
    let CommitHovercard { card, pinned, copied, on_copy, on_hover } = props;
    let palette = theme::palette();
    let header = div()
        .flex()
        .items_start()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX * 2.0))
        .px(px(theme::COMMIT_CARD_HEADER_PADDING_X_PX))
        .py(px(theme::COMMIT_CARD_HEADER_PADDING_Y_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(theme::COMMIT_CARD_SUMMARY_TEXT_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .child(card.summary.clone()),
        )
        .children(pinned.then(|| {
            div()
                .debug_selector(|| COMMIT_CARD_PIN_SELECTOR.to_owned())
                .child(icon(IconName::Pin, palette.accent))
        }));
    let body = card.body.as_ref().map(|body| {
        div()
            .id(COMMIT_CARD_BODY_ID)
            .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .text_size(px(theme::COMMIT_CARD_TEXT_PX))
            .text_color(rgb(palette.text_secondary))
            .child(body.clone())
    });
    let author = field(copy::COMMIT_CARD_AUTHOR).child(
        div()
            .flex()
            .items_center()
            .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX * 1.5))
            .child(avatar(card.initials.clone(), theme::COMMIT_CARD_AVATAR_PX))
            .child(person(&card.author, &card.author_email)),
    );
    let committer =
        field(copy::COMMIT_CARD_COMMITTER).child(person(&card.committer, &card.committer_email));
    let identities = div()
        .flex()
        .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
        .child(div().flex_1().min_w_0().child(author))
        .child(div().flex_1().min_w_0().child(committer));
    let status = copied.then(|| {
        div()
            .debug_selector(|| COMMIT_CARD_STATUS_SELECTOR.to_owned())
            .text_size(px(theme::COMMIT_CARD_LABEL_TEXT_PX))
            .text_color(rgb(palette.text_secondary))
            .child(copy::COMMIT_CARD_COPIED)
    });
    let content = div()
        .flex()
        .flex_col()
        .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
        .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
        .text_size(px(theme::COMMIT_CARD_TEXT_PX))
        .children(body)
        .child(identities)
        .child(field(copy::COMMIT_CARD_DATE).child(div().child(card.when.clone())))
        .child(field(copy::COMMIT_CARD_COMMIT).child(oid_line(&card.sha, on_copy)))
        .child(parents(card, on_copy))
        .children(refs(card, on_copy))
        .children(status);
    div()
        .id(COMMIT_CARD_ID)
        .debug_selector(|| COMMIT_CARD_SELECTOR.to_owned())
        .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
        .child(
            div()
                .debug_selector(|| COMMIT_CARD_ROOT_SELECTOR.to_owned())
                .text_size(px(theme::COMMIT_CARD_TEXT_PX))
                .child(header)
                .child(content),
        )
}
