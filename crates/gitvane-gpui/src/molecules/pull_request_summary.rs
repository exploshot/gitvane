use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{TooltipExt, avatar, badge, meta_text};
use crate::copy;
use crate::element_ids::pull_request_ci_badge_id;
use crate::model::{PullRequestRowView, initials, state_pill};
use crate::theme;

pub fn pr_state_badges(row: &PullRequestRowView) -> Vec<AnyElement> {
    row.detail
        .state
        .as_ref()
        .map(state_pill)
        .map(|pill| badge(pill.label, pill.tone).into_any_element())
        .into_iter()
        .chain(row.pills.iter().map(|pill| {
            let shown = badge(pill.label.clone(), pill.tone);
            match row.detail.ci.as_ref().filter(|ci| ci.pill == *pill) {
                Some(ci) => shown
                    .id(pull_request_ci_badge_id(&row.key))
                    .card_hint(ci.card.clone())
                    .into_any_element(),
                None => shown.into_any_element(),
            }
        }))
        .chain(
            row.detail
                .mergeability
                .as_ref()
                .map(|pill| badge(pill.label.clone(), pill.tone).into_any_element()),
        )
        .collect()
}

fn pr_title(row: &PullRequestRowView) -> Div {
    div()
        .min_w_0()
        .text_size(px(theme::sized(theme::TYPE_TITLE_PX)))
        .line_height(gpui::relative(theme::DETAIL_SUBJECT_LINE_HEIGHT))
        .font_weight(FontWeight::SEMIBOLD)
        .child(SharedString::from(row.title.clone()))
}

fn header(row: &PullRequestRowView) -> Div {
    layout::column(layout::NORMAL)
        .child(
            layout::inline(layout::NORMAL)
                .flex_wrap()
                .child(meta_text(copy::pr_number(row.number)))
                .children(pr_state_badges(row)),
        )
        .child(pr_title(row))
}

pub fn pr_person_row(row: &PullRequestRowView) -> Option<Div> {
    let author = row.author.as_deref()?;
    let meta = [
        row.detail.created.as_deref().map(copy::repo_pr_created),
        row.updated.as_deref().map(copy::repo_pr_updated),
        row.detail.comments.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(copy::DOT_SEPARATOR);
    Some(
        layout::inline(px(theme::INLINE_GROUP_GAP_PX))
            .child(
                avatar(initials(author), theme::AVATAR_DETAIL_PX).image(row.author_picture.clone()),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(theme::sized(theme::DETAIL_IDENTITY_NAME_TEXT_PX)))
                            .child(SharedString::from(author.to_owned())),
                    )
                    .when(!meta.is_empty(), |column| {
                        column.child(
                            div()
                                .truncate()
                                .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
                                .text_color(rgb(theme::palette().text_muted))
                                .child(SharedString::from(meta)),
                        )
                    }),
            ),
    )
}

pub fn pull_request_summary(row: &PullRequestRowView) -> Div {
    layout::column(layout::LOOSE).child(header(row)).children(pr_person_row(row))
}
