use crate::molecules::content_layout as layout;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, HighlightStyle, Hsla, Role, SharedString, Stateful,
    StyledText, Window, div, px, relative, rgb, transparent_black,
};

use crate::atoms::{
    AvatarSource, BadgeTone, IconButtonKind, IconName, IconSize, SharedClickHandler, TooltipExt,
    avatar, badge, icon_button, icon_sized, keyboard_row, meta_text, named, press,
    pull_request_state_icon, ref_chip, status_icon,
};
use crate::copy;
use crate::element_ids::{
    pull_request_author_id, pull_request_ci_id, pull_request_row_id, pull_request_row_selector,
    pull_request_stack_toggle_id,
};
use crate::model::{
    PrDensity, PullRequestRowView, RefRowKind, RowCi, StackKey, StackLeads, TooltipCard, initials,
};
use crate::molecules::{label_badges, reviewer_stack};
use crate::theme::{self, ThemeStyle};

pub fn ci_status(key: &str, ci: &RowCi) -> Stateful<Div> {
    let color = ci.tone.color();
    layout::inline(layout::COMPACT)
        .id(pull_request_ci_id(key))
        .card_hint(ci.card.clone())
        .flex_none()
        .child(status_icon(ci.status, color))
        .child(meta_text(ci.pill.label.clone()).text_color(rgb(color)))
}

fn row_ci(key: &str, ci: &RowCi, on_checks: Option<&SharedClickHandler>) -> AnyElement {
    let selector = pull_request_ci_id(key);
    let status = ci_status(key, ci).debug_selector(move || selector.to_string());
    let Some(on_checks) = on_checks.map(Rc::clone) else {
        return status.into_any_element();
    };
    status
        .cursor_pointer()
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_checks(event, window, cx)
        })
        .into_any_element()
}

fn change_stats(additions: i64, deletions: i64) -> Div {
    let palette = theme::palette();
    layout::row(layout::COMPACT)
        .flex_none()
        .type_secondary()
        .child(div().text_color(rgb(palette.success)).child(copy::pr_additions(additions)))
        .child(div().text_color(rgb(palette.danger)).child(copy::pr_deletions(deletions)))
}

pub struct StackDisclosure {
    hidden: Option<usize>,
    on_toggle: SharedClickHandler,
}

impl StackDisclosure {
    pub fn of(
        row: &PullRequestRowView,
        stacks: &StackLeads,
        on_toggle: impl FnOnce(StackKey) -> SharedClickHandler,
    ) -> Option<Self> {
        let lead = stacks.get(&row.key).filter(|lead| !lead.followers.is_empty())?;
        Some(Self {
            hidden: lead.collapsed.then_some(lead.followers.len()),
            on_toggle: on_toggle(lead.key.clone()),
        })
    }
}

fn stack_toggle(key: &str, disclosure: StackDisclosure) -> Div {
    let (glyph, label) = if disclosure.hidden.is_some() {
        (IconName::ChevronRight, copy::REPO_PR_STACK_EXPAND)
    } else {
        (IconName::ChevronDown, copy::REPO_PR_STACK_COLLAPSE)
    };
    let on_toggle = disclosure.on_toggle;
    let toggle = icon_button(
        pull_request_stack_toggle_id(key),
        glyph,
        label,
        IconButtonKind::Compact,
        press(move |event, window, cx| {
            cx.stop_propagation();
            on_toggle(event, window, cx)
        }),
    );
    layout::inline(layout::COMPACT)
        .flex_none()
        .child(toggle)
        .children(disclosure.hidden.map(|count| meta_text(copy::repo_pr_stack_hidden(count))))
}

pub struct PullRequestRowOptions {
    pub branch_color: Option<usize>,
    pub shows_repository: bool,
    pub density: PrDensity,
    pub shows_updated: bool,
    pub title_marks: Vec<Range<usize>>,
    pub offline: Vec<String>,
    pub review_pending: bool,
    pub stack: Option<StackDisclosure>,
    pub on_checks: Option<SharedClickHandler>,
}

impl PullRequestRowOptions {
    pub fn dashboard(density: PrDensity) -> Self {
        Self {
            branch_color: None,
            shows_repository: true,
            density,
            shows_updated: true,
            title_marks: Vec::new(),
            offline: Vec::new(),
            review_pending: false,
            stack: None,
            on_checks: None,
        }
    }
}

fn title_text(title: &str, marks: &[Range<usize>]) -> StyledText {
    let highlight = HighlightStyle {
        background_color: Some(theme::palette().found_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    StyledText::new(SharedString::from(title.to_owned()))
        .with_highlights(marks.iter().map(|mark| (mark.clone(), highlight)))
}

fn meta_items(row: &PullRequestRowView, options: &PullRequestRowOptions) -> Vec<AnyElement> {
    let mut items: Vec<AnyElement> = Vec::new();
    items.extend(
        options
            .shows_repository
            .then(|| meta_text(row.repository.clone()).min_w_0().truncate().into_any_element()),
    );
    items.extend(row.author.as_deref().map(|author| {
        author_chip(&row.key, author, row.author_picture.clone()).into_any_element()
    }));
    items.extend(row.detail.author_is_bot.then(|| {
        icon_sized(IconName::Bot, IconSize::Tiny, theme::palette().text_muted).into_any_element()
    }));
    items.extend(row.account.clone().map(|account| meta_text(account).into_any_element()));
    items.extend(row.detail.created.clone().map(|created| meta_text(created).into_any_element()));
    items.extend(row.updated.as_deref().filter(|_| options.shows_updated).map(|updated| {
        meta_text(format!("{}{updated}", copy::REPO_PR_UPDATED_PREFIX)).into_any_element()
    }));
    items.extend(
        row.detail
            .self_reviewed
            .then(|| badge(copy::REPO_PR_SELF_REVIEWED, BadgeTone::Warning).into_any_element()),
    );
    items.extend(
        label_badges(row.detail.labels.as_deref(), theme::REPO_PR_ROW_LABELS_MAX)
            .map(IntoElement::into_any_element),
    );
    items.extend(row.detail.ci.as_ref().map(|ci| row_ci(&row.key, ci, options.on_checks.as_ref())));
    items.extend(
        row.detail
            .change
            .map(|change| change_stats(change.additions, change.deletions).into_any_element()),
    );
    items
        .extend(row.detail.comments.clone().map(|comments| meta_text(comments).into_any_element()));
    items.extend(options.offline.iter().cloned().map(|text| meta_text(text).into_any_element()));
    items.extend(row.detail.stack_designation.clone().map(|designation| {
        meta_text(copy::repo_pr_stack_row(&designation))
            .text_color(rgb(theme::palette().text_faint))
            .into_any_element()
    }));
    items
}

fn compact_items(row: &PullRequestRowView, options: &PullRequestRowOptions) -> Vec<AnyElement> {
    let mut items: Vec<AnyElement> = Vec::new();
    items.extend(
        options
            .shows_repository
            .then(|| meta_text(row.repository.clone()).min_w_0().truncate().into_any_element()),
    );
    items.extend(row.detail.ci.as_ref().map(|ci| row_ci(&row.key, ci, options.on_checks.as_ref())));
    items.extend(
        row.detail
            .change
            .map(|change| change_stats(change.additions, change.deletions).into_any_element()),
    );
    items.extend(options.offline.iter().cloned().map(|text| meta_text(text).into_any_element()));
    items
}

pub fn pull_request_row(
    row: &PullRequestRowView,
    mut options: PullRequestRowOptions,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = pull_request_row_selector(&row.key);
    let palette = theme::palette();
    let edge: Hsla = match (selected, row.detail.stack_name.is_some()) {
        (true, _) => rgb(palette.accent).into(),
        (false, true) => rgb(palette.text_faint).into(),
        (false, false) => transparent_black(),
    };
    let compact = options.density == PrDensity::Compact;
    let chip = row.head.as_ref().and_then(|head| head.branch.as_deref()).map(|branch| {
        let color = options.branch_color.or_else(|| Some(theme::branch_color_index(branch, None)));
        ref_chip(branch.to_owned(), color, RefRowKind::LocalBranch)
    });
    let headline = layout::inline(layout::NORMAL)
        .children(options.stack.take().map(|disclosure| stack_toggle(&row.key, disclosure)))
        .children(
            row.detail.state.as_ref().map(|state| pull_request_state_icon(state, row.detail.draft)),
        )
        .child(
            div()
                .flex_none()
                .type_secondary()
                .text_color(rgb(palette.text_muted))
                .child(copy::pr_number(row.number)),
        )
        .child(layout::flexible().truncate().child(title_text(&row.title, &options.title_marks)))
        .child(
            div()
                .flex_none()
                .w(px(theme::PR_BRANCH_WIDTH_PX))
                .h(px(theme::sized(theme::REF_CHIP_HEIGHT_PX)))
                .overflow_hidden()
                .children(chip),
        )
        .child(reviewer_stack(&row.key, row.detail.reviewers.as_deref()))
        .child(
            layout::inline(layout::COMPACT).flex_none().children(
                row.pills
                    .iter()
                    .filter(|pill| !row.detail.is_inline_pill(pill))
                    .filter(|pill| {
                        !(options.review_pending && row.detail.decision.as_ref() == Some(pill))
                    })
                    .map(|pill| badge(pill.label.clone(), pill.tone)),
            ),
        );
    let body = layout::column(layout::COMPACT)
        .id(pull_request_row_id(&row.key))
        .debug_selector(move || selector)
        .justify_center()
        .px_2()
        .h(px(options.density.row_height_px()))
        .overflow_hidden()
        .border_l_2()
        .border_color(edge)
        .when(selected, |body| body.bg(palette.accent_bg.rgba()))
        .hover(|hover| hover.bg(rgb(palette.wash_hover)))
        .cursor_pointer()
        .on_click(on_click);
    let body = keyboard_row(named(body, Role::Button, row.title.clone()));
    let meta_line = layout::inline(layout::NORMAL).overflow_hidden();
    if compact {
        body.child(
            headline.child(
                meta_line
                    .min_w_0()
                    .max_w(relative(theme::REPO_PR_COMPACT_META_MAX_FRACTION))
                    .children(compact_items(row, &options)),
            ),
        )
    } else {
        body.child(headline).child(meta_line.children(meta_items(row, &options)))
    }
}

pub fn author_chip(key: &str, author: &str, picture: Option<AvatarSource>) -> Stateful<Div> {
    layout::inline(layout::COMPACT)
        .id(pull_request_author_id(key))
        .card_hint(TooltipCard::titled(author.to_owned()))
        .child(avatar(initials(author), theme::ISSUE_AVATAR_PX).image(picture))
        .child(meta_text(author.to_owned()))
}
