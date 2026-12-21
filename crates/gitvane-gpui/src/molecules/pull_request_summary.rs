use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{avatar, badge, meta_text};
use crate::copy;
use crate::model::{PullRequestRowView, initials, state_pill};
use crate::theme;

fn header(row: &PullRequestRowView) -> Div {
    let state = row.detail.state.as_ref().map(state_pill);
    layout::column(layout::NORMAL)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(meta_text(copy::pr_number(row.number)))
                .children(state.map(|pill| badge(pill.label, pill.tone)))
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone)))
                .children(
                    row.detail
                        .mergeability
                        .as_ref()
                        .map(|pill| badge(pill.label.clone(), pill.tone)),
                ),
        )
        .child(
            div()
                .min_w_0()
                .text_size(px(theme::TYPE_TITLE_PX))
                .line_height(gpui::relative(theme::DETAIL_SUBJECT_LINE_HEIGHT))
                .font_weight(FontWeight::SEMIBOLD)
                .child(SharedString::from(row.title.clone())),
        )
}

fn person_row(row: &PullRequestRowView) -> Option<Div> {
    let author = row.author.as_deref()?;
    let meta = [
        row.detail.created.as_deref().map(copy::repo_pr_created),
        row.updated.as_deref().map(copy::repo_pr_updated),
        row.detail.comments.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(copy::REPO_PR_META_SEPARATOR);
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
                            .text_size(px(theme::DETAIL_IDENTITY_NAME_TEXT_PX))
                            .child(SharedString::from(author.to_owned())),
                    )
                    .when(!meta.is_empty(), |column| {
                        column.child(
                            div()
                                .truncate()
                                .text_size(px(theme::TEXT_DETAIL_PX))
                                .text_color(rgb(theme::palette().text_muted))
                                .child(SharedString::from(meta)),
                        )
                    }),
            ),
    )
}

pub fn pull_request_summary(row: &PullRequestRowView) -> Div {
    layout::column(layout::LOOSE).child(header(row)).children(person_row(row))
}
