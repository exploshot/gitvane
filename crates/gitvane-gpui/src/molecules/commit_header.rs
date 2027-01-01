use crate::molecules::content_layout as layout;
use std::rc::Rc;
use texts::Caption;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{App, Div, FontWeight, SharedString, Stateful, Window, div, px, relative, rgb};

use super::commit_hash::{CommitHash, HashAction, commit_hash};
use super::commit_identity::commit_identity;
use super::issue_text::{IssueHover, IssueOpen, issue_links};
use crate::atoms::{RunOpen, agent_mark, markdown_text, text_action};
use crate::copy;
use crate::element_ids::{
    DETAIL_AGENT_MARK_ID, DETAIL_BODY_ID, DETAIL_CHANGE_ROW_SELECTOR, DETAIL_COMMIT_ROW_SELECTOR,
    DETAIL_EXPLAIN_ID, DETAIL_ISSUE_TEXT_ID, DETAIL_MERGE_NOTE_SELECTOR,
    DETAIL_PARENT_ROW_SELECTOR, DETAIL_ROOT_NOTE_SELECTOR,
};
use crate::model::times::relative_long;
use crate::model::{AgentMarkView, CommitHeader};
use crate::theme::{self, ThemeStyle};

pub struct CommitHeaderProps<'a> {
    pub header: &'a CommitHeader,
    pub now: i64,
    pub on_reveal: &'a HashAction,
    pub on_explain: &'a HashAction,
    pub issue_binding: ReferenceBinding<'a>,
    pub on_issue: &'a IssueOpen,
    pub on_issue_hover: &'a IssueHover,
    pub agent_mark: Option<&'a AgentMarkView>,
    pub on_open_run: &'a RunOpen,
}

fn label(text: impl Into<SharedString>) -> Div {
    div().flex_none().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

fn note(text: impl Into<SharedString>, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .mt(px(theme::SPACE_8_PX))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .text_color(rgb(theme::palette().text_secondary))
        .child(text.into())
}

fn row(selector: &'static str) -> Div {
    layout::inline(px(theme::SPACE_8_PX)).debug_selector(move || selector.to_owned())
}

fn hash(props: &CommitHeaderProps, sha: &str, explanation: Option<Caption>) -> Div {
    commit_hash(&CommitHash { sha, explanation, on_reveal: props.on_reveal })
}

fn explain_button(props: &CommitHeaderProps) -> Stateful<Div> {
    let sha = props.header.sha.clone();
    let on_explain = Rc::clone(props.on_explain);
    text_action(
        DETAIL_EXPLAIN_ID,
        copy::COMMON_EXPLAIN.as_str(),
        Some(Box::new(move |_, _: &mut Window, cx: &mut App| on_explain(&sha, cx))),
    )
}

fn parent_row(props: &CommitHeaderProps, index: usize, sha: &str) -> Div {
    let (title, hint) = if index == 0 {
        (copy::HASH_PREVIOUS, copy::HASH_PREVIOUS_HINT)
    } else {
        (copy::HASH_MERGED, copy::HASH_MERGED_HINT)
    };
    row(DETAIL_PARENT_ROW_SELECTOR).child(label(title).underline().text_decoration_1()).child(hash(
        props,
        sha,
        Some(hint.into()),
    ))
}

pub fn commit_header(props: &CommitHeaderProps) -> Div {
    let header = props.header;
    let palette = theme::palette();
    let parents = &header.parents;
    let committed =
        SharedString::from(copy::detail_committed(relative_long(props.now, header.committed_at)));
    gpui_base::v_flex()
        .flex_none()
        .px(px(theme::SPACE_16_PX))
        .pt(px(theme::SPACE_16_PX))
        .child(
            div()
                .text_size(px(theme::sized(theme::TYPE_TITLE_PX)))
                .line_height(relative(theme::DETAIL_SUBJECT_LINE_HEIGHT))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child(issue_links(
                    DETAIL_ISSUE_TEXT_ID,
                    header.summary.clone(),
                    props.issue_binding,
                    Rc::clone(props.on_issue),
                    Rc::clone(props.on_issue_hover),
                )),
        )
        .child(div().mt(px(theme::SPACE_12_PX)).child(commit_identity(
            &header.author,
            &header.initials,
            header.picture.clone(),
            &committed,
        )))
        .child(
            layout::column(px(theme::SPACE_4_PX))
                .mt(px(theme::SPACE_12_PX))
                .font_family(theme::MONO_FONT_FAMILY)
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .children(header.change_id.clone().map(|change_id| {
                    row(DETAIL_CHANGE_ROW_SELECTOR)
                        .child(
                            label(copy::DETAIL_CHANGE_LABEL)
                                .w(px(theme::DETAIL_HASH_LABEL_WIDTH_PX)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(palette.text_secondary))
                                .child(change_id),
                        )
                }))
                .child(
                    row(DETAIL_COMMIT_ROW_SELECTOR)
                        .child(
                            label(copy::DETAIL_COMMIT_LABEL)
                                .w(px(theme::DETAIL_HASH_LABEL_WIDTH_PX)),
                        )
                        .child(hash(props, &header.sha, None))
                        .child(explain_button(props))
                        .children(props.agent_mark.map(|mark| {
                            let (run, open) = (mark.run, Rc::clone(props.on_open_run));
                            agent_mark(DETAIL_AGENT_MARK_ID, mark.hint.clone(), move |cx| {
                                open(run, cx)
                            })
                        })),
                )
                .children(
                    parents.iter().enumerate().map(|(index, sha)| parent_row(props, index, sha)),
                )
                .children(parents.is_empty().then(|| {
                    row(DETAIL_PARENT_ROW_SELECTOR)
                        .child(
                            label(copy::DETAIL_PARENT_LABEL)
                                .w(px(theme::DETAIL_HASH_LABEL_WIDTH_PX)),
                        )
                        .child(
                            div()
                                .text_color(rgb(palette.text_secondary))
                                .child(copy::DETAIL_ROOT_PARENT),
                        )
                })),
        )
        .children(
            parents.is_empty().then(|| note(copy::DETAIL_ROOT_DIFF, DETAIL_ROOT_NOTE_SELECTOR)),
        )
        .children(
            (parents.len() > 1)
                .then(|| note(copy::HASH_MERGE_EXPLANATION, DETAIL_MERGE_NOTE_SELECTOR)),
        )
        .children(header.body.clone().map(|body| {
            div()
                .my(px(theme::SPACE_12_PX))
                .type_primary()
                .child(markdown_text(DETAIL_BODY_ID, body))
        }))
}
