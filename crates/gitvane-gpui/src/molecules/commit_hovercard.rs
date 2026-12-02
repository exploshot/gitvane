use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{AvatarSource, BadgeTone, IconName, avatar, badge, icon, pressable, ref_chip};
use crate::copy;
use crate::element_ids::{
    COMMIT_CARD_BODY_ID, COMMIT_CARD_ID, COMMIT_CARD_ISSUE_COPY_SELECTOR,
    COMMIT_CARD_ISSUE_OPEN_ID, COMMIT_CARD_ISSUE_SELECTOR, COMMIT_CARD_PIN_SELECTOR,
    COMMIT_CARD_ROOT_SELECTOR, COMMIT_CARD_STATUS_SELECTOR, commit_card_copy_selector,
    commit_card_ref_selector,
};
use crate::model::CommitCardView;
use crate::molecules::{
    HashAction, IssueHover, IssueOpen, copy_button, hash_copy_button, hovercard_frame,
    hovercard_header, issue_ranges,
};
use crate::theme;
use gpui_base::v_flex;

pub type HovercardActions = (HashAction, IssueOpen, IssueHover);

pub struct CommitHovercard<'a> {
    pub card: &'a CommitCardView,
    pub pinned: bool,
    pub copied: bool,
    pub issue_binding: ReferenceBinding<'a>,
    pub on_copy: &'a HashAction,
    pub on_issue: &'a IssueOpen,
    pub on_issue_hover: &'a IssueHover,
}

fn field(label: &'static str) -> Div {
    v_flex().gap(px(theme::COMMIT_CARD_FIELD_GAP_PX)).child(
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

pub fn identity(
    initials: &SharedString,
    picture: Option<AvatarSource>,
    name: &SharedString,
    detail: &SharedString,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_IDENTITY_ROW_GAP_PX))
        .child(avatar(initials.clone(), theme::COMMIT_CARD_AVATAR_PX).image(picture))
        .child(person(name, detail))
}

pub fn copy_target(selector: String, text: &str, on_copy: &HashAction) -> impl IntoElement {
    let action = std::rc::Rc::clone(on_copy);
    let target = text.to_owned();
    hash_copy_button(selector.into(), text, IconName::Copy, move |_, _, cx| action(&target, cx))
}

pub fn issue_key(summary: &str, binding: ReferenceBinding) -> Option<SharedString> {
    let range = issue_ranges(summary, binding).next()?;
    summary.get(range).map(|key| SharedString::from(key.to_owned()))
}

pub fn issue_pill(
    key: SharedString,
    on_copy: &HashAction,
    on_issue: &IssueOpen,
    on_hover: &IssueHover,
) -> Div {
    let action = std::rc::Rc::clone(on_copy);
    let open = std::rc::Rc::clone(on_issue);
    let target = key.to_string();
    let opened = key.clone();
    let hover = std::rc::Rc::clone(on_hover);
    let hovered_key = key.clone();
    div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX))
        .mt(px(theme::COMMIT_CARD_ISSUE_MARGIN_TOP_PX))
        .child(
            pressable(
                div()
                    .debug_selector(|| COMMIT_CARD_ISSUE_SELECTOR.to_owned())
                    .child(badge(key, BadgeTone::Accent)),
                COMMIT_CARD_ISSUE_OPEN_ID,
                true,
                move |_, window, cx| open(&opened, window.mouse_position(), cx),
            )
            .on_hover(move |entered, window, cx| {
                hover(&hovered_key, *entered, window.mouse_position(), cx)
            }),
        )
        .child(copy_button(
            SharedString::from(COMMIT_CARD_ISSUE_COPY_SELECTOR),
            copy::COMMIT_CARD_COPY_ISSUE.to_owned(),
            IconName::Copy,
            move |_, _, cx| action(&target, cx),
        ))
}

fn oid_line(sha: &str, on_copy: &HashAction) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .child(div().min_w_0().child(SharedString::from(sha.to_owned())))
        .child(copy_target(commit_card_copy_selector(sha), sha, on_copy))
}

fn parents(card: &CommitCardView, on_copy: &HashAction) -> Div {
    let palette = theme::palette();
    let lines = if card.parents.is_empty() {
        div().text_color(rgb(palette.text_secondary)).child(copy::COMMIT_CARD_ROOT)
    } else {
        v_flex()
            .gap(px(theme::COMMIT_CARD_PARENT_LINE_GAP_PX))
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
    let CommitHovercard { card, pinned, copied, issue_binding, on_copy, on_issue, on_issue_hover } =
        props;
    let palette = theme::palette();
    let header = hovercard_header()
        .flex()
        .items_start()
        .gap(px(theme::COMMIT_CARD_IDENTITY_GAP_PX))
        .child(div().flex_1().min_w_0().child(card.summary.clone()))
        .children(pinned.then(|| {
            div()
                .debug_selector(|| COMMIT_CARD_PIN_SELECTOR.to_owned())
                .child(icon(IconName::Pin, palette.accent))
        }))
        .children(
            issue_key(&card.summary, issue_binding)
                .map(|key| issue_pill(key, on_copy, on_issue, on_issue_hover)),
        );
    let body = card.body.as_ref().map(|body| {
        div()
            .id(COMMIT_CARD_BODY_ID)
            .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .text_size(px(theme::COMMIT_CARD_TEXT_PX))
            .text_color(rgb(palette.text_secondary))
            .child(body.clone())
    });
    let author = field(copy::COMMIT_CARD_AUTHOR).child(identity(
        &card.initials,
        card.picture.clone(),
        &card.author,
        &card.author_email,
    ));
    let committer =
        field(copy::COMMIT_CARD_COMMITTER).child(person(&card.committer, &card.committer_email));
    let identities = div()
        .flex()
        .gap(px(theme::COMMIT_CARD_FIELDS_GAP_PX))
        .child(div().flex_1().min_w_0().child(author))
        .child(div().flex_1().min_w_0().child(committer));
    let status = copied.then(|| {
        div()
            .debug_selector(|| COMMIT_CARD_STATUS_SELECTOR.to_owned())
            .text_size(px(theme::COMMIT_CARD_LABEL_TEXT_PX))
            .text_color(rgb(palette.text_secondary))
            .child(copy::COMMIT_CARD_COPIED)
    });
    let content = v_flex()
        .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
        .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
        .text_size(px(theme::COMMIT_CARD_TEXT_PX))
        .children(body)
        .child(
            v_flex()
                .gap(px(theme::COMMIT_CARD_FIELDS_GAP_PX))
                .child(identities)
                .child(field(copy::COMMIT_CARD_DATE).child(div().child(card.when.clone())))
                .child(field(copy::COMMIT_CARD_COMMIT).child(oid_line(&card.sha, on_copy)))
                .child(parents(card, on_copy))
                .children(refs(card, on_copy)),
        )
        .children(status);
    hovercard_frame(COMMIT_CARD_ID).child(
        div().debug_selector(|| COMMIT_CARD_ROOT_SELECTOR.to_owned()).child(header).child(content),
    )
}
