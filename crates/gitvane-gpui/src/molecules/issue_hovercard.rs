use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, div, px, rgb};

use crate::atoms::{
    BadgeTone, ClickHandler, avatar, badge, muted_text, secondary_button, skeleton_line, status_dot,
};
use crate::copy;
use crate::element_ids::{ISSUE_CARD_OPEN_ID, ISSUE_CARD_SELECTOR, issue_source_row_id};
use crate::model::{CardTarget, CardValue, CardView, initials};
use crate::molecules::{hovercard_frame, hovercard_header, menu_row};
use crate::theme;
use gpui_base::v_flex;

fn value_row(value: &CardValue) -> Div {
    let palette = theme::palette();
    let text = if value.chip {
        badge(SharedString::from(value.text.clone()), BadgeTone::Neutral)
            .text_color(rgb(palette.text_secondary))
            .into_any_element()
    } else {
        div().flex_1().min_w_0().truncate().child(value.text.clone()).into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .children(
            value.avatar.as_ref().map(|login| avatar(initials(login), theme::ISSUE_AVATAR_PX)),
        )
        .children(value.color.map(status_dot))
        .child(text)
        .children(value.tag.as_ref().map(|tag| {
            div().flex_none().child(badge(SharedString::from(tag.clone()), BadgeTone::Neutral))
        }))
}

fn list_field(label: &'static str, items: &[CardValue]) -> Div {
    let body = div().flex().gap_1().children(items.iter().map(value_row));
    let body = if items.iter().all(|item| item.chip) { body.flex_wrap() } else { body.flex_col() };
    v_flex().child(muted_text(label)).child(body)
}

pub fn card_sections(card: &CardView) -> Div {
    v_flex().gap(px(theme::SPACE_12_PX)).children(
        card.sections
            .iter()
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(label, lines)| list_field(label, lines)),
    )
}

pub type SourcePick = Rc<dyn Fn(usize, &mut App)>;

pub struct SourcePicker {
    pub items: Vec<(String, bool)>,
    pub on_pick: SourcePick,
}

fn source_picker(picker: &SourcePicker) -> Div {
    v_flex().children(picker.items.iter().enumerate().map(|(index, (label, chosen))| {
        let on_pick = Rc::clone(&picker.on_pick);
        let shown = if *chosen { copy::issue_source_chosen(label) } else { label.clone() };
        menu_row(
            SharedString::from(issue_source_row_id(index)),
            shown,
            false,
            Some(Box::new(move |_, _, cx| on_pick(index, cx))),
        )
    }))
}

pub fn issue_hovercard(
    card: &CardView,
    sources: Option<&SourcePicker>,
    on_open: ClickHandler,
) -> impl IntoElement + use<> {
    let palette = theme::palette();
    let open_label = match &card.target {
        CardTarget::Issue | CardTarget::PullRequest(_) => copy::ISSUE_OPEN,
        CardTarget::Link(_) => copy::REPO_PR_OPEN_BROWSER,
    };
    hovercard_frame(ISSUE_CARD_SELECTOR)
        .child(hovercard_header().child(card.heading.clone()))
        .child(
            v_flex()
                .gap(px(theme::SPACE_12_PX))
                .p(px(theme::SPACE_14_PX))
                .children(card.description.as_ref().map(|text| {
                    div()
                        .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
                        .overflow_hidden()
                        .text_color(rgb(palette.text_secondary))
                        .child(text.clone())
                }))
                .children((!card.badges.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(card.badges.iter().map(|(label, tone)| badge(*label, *tone)))
                }))
                .children(sources.map(source_picker))
                .child(card_sections(card))
                .child(secondary_button(ISSUE_CARD_OPEN_ID, open_label, on_open)),
        )
}

pub fn issue_hovercard_loading() -> impl IntoElement + use<> {
    hovercard_frame(ISSUE_CARD_SELECTOR)
        .child(hovercard_header().child(copy::ISSUE_PILL_JOB))
        .child(
            v_flex()
                .gap(px(theme::SPACE_12_PX))
                .p(px(theme::SPACE_14_PX))
                .child(skeleton_line(theme::ISSUE_CARD_SKELETON_LONG))
                .child(skeleton_line(theme::ISSUE_CARD_SKELETON_SHORT)),
        )
}
