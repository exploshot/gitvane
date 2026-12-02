use std::rc::Rc;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{Div, FontWeight, div, px, relative, rgb};

use super::commit_hash::{CommitHash, HashAction, commit_hash};
use super::commit_identity::commit_identity;
use super::issue_text::{IssueHover, IssueOpen, issue_links};
use crate::copy;
use crate::element_ids::{
    DETAIL_BODY_SELECTOR, DETAIL_COMMIT_ROW_SELECTOR, DETAIL_HEADER_SELECTOR, DETAIL_ISSUE_TEXT_ID,
    DETAIL_MERGE_NOTE_SELECTOR, DETAIL_PARENT_ROW_SELECTOR, DETAIL_ROOT_NOTE_SELECTOR,
};
use crate::model::CommitHeader;
use crate::theme;

pub struct CommitHeaderProps<'a> {
    pub header: &'a CommitHeader,
    pub copied: Option<&'a str>,
    pub on_reveal: &'a HashAction,
    pub on_copy: &'a HashAction,
    pub issue_binding: ReferenceBinding<'a>,
    pub on_issue: &'a IssueOpen,
    pub on_issue_hover: &'a IssueHover,
}

fn label(text: &'static str) -> Div {
    div().flex_none().text_color(rgb(theme::palette().text_muted)).child(text)
}

fn note(text: &'static str, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .mt(px(theme::DETAIL_NOTE_GAP_PX))
        .text_size(px(theme::DETAIL_HASH_TEXT_PX))
        .text_color(rgb(theme::palette().text_secondary))
        .child(text)
}

fn row(selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .flex()
        .items_center()
        .gap(px(theme::DETAIL_HASH_CELL_GAP_PX))
}

fn hash(props: &CommitHeaderProps, sha: &str, explanation: Option<&'static str>) -> Div {
    commit_hash(&CommitHash {
        sha,
        explanation,
        copied: props.copied == Some(sha),
        on_reveal: props.on_reveal,
        on_copy: props.on_copy,
    })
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
        Some(hint),
    ))
}

pub fn commit_header(props: &CommitHeaderProps) -> Div {
    let header = props.header;
    let palette = theme::palette();
    let parents = &header.parents;
    div()
        .debug_selector(|| DETAIL_HEADER_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .px(px(theme::DETAIL_PADDING_PX))
        .pt(px(theme::DETAIL_PADDING_PX))
        .child(
            div()
                .text_size(px(theme::DETAIL_SUBJECT_TEXT_PX))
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
        .child(div().mt(px(theme::DETAIL_SECTION_GAP_PX)).child(commit_identity(
            &header.author,
            &header.initials,
            header.picture.clone(),
            &header.committed,
        )))
        .child(
            div()
                .mt(px(theme::DETAIL_SECTION_GAP_PX))
                .flex()
                .flex_col()
                .gap(px(theme::DETAIL_HASH_ROW_GAP_PX))
                .font_family(theme::MONO_FONT_FAMILY)
                .text_size(px(theme::DETAIL_HASH_TEXT_PX))
                .child(
                    row(DETAIL_COMMIT_ROW_SELECTOR)
                        .child(
                            label(copy::DETAIL_COMMIT_LABEL)
                                .w(px(theme::DETAIL_HASH_LABEL_WIDTH_PX)),
                        )
                        .child(hash(props, &header.sha, None)),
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
                .debug_selector(|| DETAIL_BODY_SELECTOR.to_owned())
                .my(px(theme::DETAIL_SECTION_GAP_PX))
                .text_size(px(theme::DETAIL_BODY_TEXT_PX))
                .line_height(relative(theme::DETAIL_BODY_LINE_HEIGHT))
                .text_color(rgb(palette.text_secondary))
                .child(body)
        }))
}
