use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px};
use gpui_base::v_flex;

use super::{DropdownAlign, disabled_reason, dropdown_host, menu_highlight, menu_row};
use crate::atoms::{
    ActionHandler, BadgeTone, HoverHandler, IconName, TooltipExt, action_click, badge,
    control_button, control_button_bare, press_if,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_CREDENTIAL_ID, REVIEW_ISSUE_MENU_ID, REVIEW_ISSUE_ROW_PREFIX, REVIEW_ISSUES_SELECTOR,
    REVIEW_PATCH_ID, REVIEW_PREVIEW_ID, verdict_id,
};
use crate::model::IssueMenuEntry;
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewIssueEvent {
    SetOpen(bool),
    Toggle { key: String, link: bool },
}

pub struct ReviewIssueMenu<'a> {
    pub open: bool,
    pub entries: &'a [IssueMenuEntry],
}

pub struct ReviewHeaderControls<'a> {
    pub preview: (bool, &'static str),
    pub patch: (bool, &'static str),
    pub credential_pending: bool,
    pub issues: &'a [SharedString],
    pub issue_menu: ReviewIssueMenu<'a>,
}

fn header_button(
    id: &'static str,
    glyph: IconName,
    label: &'static str,
    (enabled, tooltip): (bool, &'static str),
    hover: Option<HoverHandler>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let button = control_button_bare(id, glyph, Some(label.into()), enabled, on_click);
    match hover {
        Some(hover) => button.on_hover(hover),
        None => button.hint(tooltip),
    }
    .h(px(theme::CONTROL_H_PX))
    .debug_selector(|| id.to_owned())
}

fn issue_menu(menu: &ReviewIssueMenu<'_>, on_issue: &ActionHandler<ReviewIssueEvent>) -> Div {
    let panel = menu.open.then(|| {
        let rows = menu.entries.iter().map(|entry| {
            let event =
                ReviewIssueEvent::Toggle { key: entry.key.to_string(), link: !entry.linked };
            let row = menu_row(
                verdict_id(REVIEW_ISSUE_ROW_PREFIX, &entry.key),
                entry.label.clone(),
                false,
                press_if(true, action_click(on_issue, event)),
            );
            menu_highlight(row, entry.linked).into_any_element()
        });
        let body = if menu.entries.is_empty() {
            v_flex().child(disabled_reason(copy::REVIEW_ISSUE_NONE))
        } else {
            v_flex().children(rows)
        };
        body.into_any_element()
    });
    let dismiss = Rc::clone(on_issue);
    let trigger = control_button(
        REVIEW_ISSUE_MENU_ID,
        IconName::Tag,
        None,
        copy::REVIEW_ISSUE_LINK.into(),
        press_if(true, action_click(on_issue, ReviewIssueEvent::SetOpen(!menu.open))),
    )
    .h(px(theme::CONTROL_H_PX))
    .debug_selector(|| REVIEW_ISSUE_MENU_ID.to_owned());
    dropdown_host(
        REVIEW_ISSUE_MENU_ID,
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(ReviewIssueEvent::SetOpen(false), cx),
    )
}

pub fn review_header_controls(
    props: &ReviewHeaderControls<'_>,
    on_issue: &ActionHandler<ReviewIssueEvent>,
    on_preview: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_preview_hover: Option<HoverHandler>,
    on_patch: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_8_PX))
        .children((!props.issues.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(theme::SPACE_8_PX))
                .id(REVIEW_ISSUES_SELECTOR)
                .hint(copy::REVIEW_REFERENCED_ISSUE)
                .debug_selector(|| REVIEW_ISSUES_SELECTOR.to_owned())
                .children(props.issues.iter().map(|key| badge(key.clone(), BadgeTone::Accent)))
        }))
        .child(issue_menu(&props.issue_menu, on_issue))
        .children(props.credential_pending.then(|| {
            badge(copy::REVIEW_CREDENTIAL_PENDING, BadgeTone::Warning)
                .id(REVIEW_CREDENTIAL_ID)
                .hint(copy::ACCOUNT_CREDENTIAL_PENDING)
                .debug_selector(|| REVIEW_CREDENTIAL_ID.to_owned())
        }))
        .child(header_button(
            REVIEW_PREVIEW_ID,
            IconName::Eye,
            copy::REVIEW_PREVIEW,
            props.preview,
            on_preview_hover,
            on_preview,
        ))
        .child(header_button(
            REVIEW_PATCH_ID,
            IconName::Download,
            copy::REVIEW_PATCH_DOWNLOAD,
            props.patch,
            None,
            on_patch,
        ))
}
