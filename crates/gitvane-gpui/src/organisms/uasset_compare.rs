use std::collections::HashSet;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, Div, SharedString, Window, px, rgb};
use shared_types::{UassetSummaryRead, text_safety};

use crate::atoms::muted_text;
use crate::copy;
use crate::element_ids::{UASSET_COMPARE_SELECTOR, UASSET_TABLE_SELECTOR, lfs_download_id};
use crate::model::{DiffLayout, UassetPreview, UassetReady, uasset_notice_line};
use crate::molecules::{LfsDownloadState, lfs_download_row};
use crate::organisms::image_compare;
use crate::theme;
use gpui_base::v_flex;

const ROW_TEXT_LIMIT: usize = 256;

#[derive(IntoElement)]
pub struct UassetCompare {
    before: Option<UassetPreview>,
    after: Option<UassetPreview>,
    before_lfs: Option<LfsDownloadState>,
    after_lfs: Option<LfsDownloadState>,
    layout: DiffLayout,
    key: SharedString,
    slice: usize,
}

pub fn uasset_compare(
    before: Option<&UassetPreview>,
    after: Option<&UassetPreview>,
    before_lfs: Option<LfsDownloadState>,
    after_lfs: Option<LfsDownloadState>,
    layout: DiffLayout,
    key: impl Into<SharedString>,
    slice: usize,
) -> UassetCompare {
    UassetCompare {
        before: before.cloned(),
        after: after.cloned(),
        before_lfs,
        after_lfs,
        layout,
        key: key.into(),
        slice,
    }
}

fn classify(preview: Option<&UassetPreview>) -> (Option<&UassetReady>, Option<&UassetSummaryRead>) {
    match preview {
        Some(UassetPreview::Ready(ready)) => (Some(ready), None),
        Some(UassetPreview::Notice(notice)) => (None, Some(notice)),
        Some(UassetPreview::Loading) | None => (None, None),
    }
}

fn changed_text(before: Option<&str>, after: Option<&str>, empty: &'static str) -> String {
    let safe = |value: &str| safe_row_text(value.to_owned());
    match (before, after) {
        (Some(before), Some(after)) if before != after => {
            format!("{}{}{}", safe(before), copy::SPACED_ARROW, safe(after))
        }
        (_, Some(after)) => safe(after),
        (Some(before), None) => safe(before),
        (None, None) => empty.to_owned(),
    }
}

fn imports_delta(before: &[String], after: &[String]) -> (usize, usize) {
    let before_set: HashSet<&str> = before.iter().map(String::as_str).collect();
    let after_set: HashSet<&str> = after.iter().map(String::as_str).collect();
    let added = after.iter().filter(|package| !before_set.contains(package.as_str())).count();
    let removed = before.iter().filter(|package| !after_set.contains(package.as_str())).count();
    (added, removed)
}

fn safe_row_text(value: String) -> String {
    let filtered: String = value
        .chars()
        .filter(|character| !character.is_control() && !text_safety::is_bidi_control(*character))
        .collect();
    if filtered.chars().count() <= ROW_TEXT_LIMIT {
        return filtered;
    }
    let mut truncated: String = filtered.chars().take(ROW_TEXT_LIMIT).collect();
    truncated.push('…');
    truncated
}

fn field_row(label: &'static str, value: String) -> Div {
    v_flex().gap_1().child(muted_text(label)).child(layout::flexible().child(value))
}

impl RenderOnce for UassetCompare {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (before_ready, before_notice) = classify(self.before.as_ref());
        let (after_ready, after_notice) = classify(self.after.as_ref());
        let body = match (before_ready, after_ready) {
            (None, None) => {
                let notice = after_notice.or(before_notice);
                let line = notice.map_or(copy::UASSET_ABSENT, uasset_notice_line);
                let before_lfs = self.before_lfs.map(|state| {
                    lfs_download_row(lfs_download_id(&format!("{}-before", self.key)), state)
                });
                let after_lfs = self.after_lfs.map(|state| {
                    lfs_download_row(lfs_download_id(&format!("{}-after", self.key)), state)
                });
                v_flex()
                    .flex_1()
                    .gap_1()
                    .child(muted_text(line))
                    .children(before_lfs)
                    .children(after_lfs)
                    .into_any_element()
            }
            _ => {
                let before_thumbnail = before_ready.and_then(|ready| ready.thumbnail.clone());
                let after_thumbnail = after_ready.and_then(|ready| ready.thumbnail.clone());
                let thumbnails = image_compare(
                    before_thumbnail.as_ref(),
                    after_thumbnail.as_ref(),
                    None,
                    None,
                    self.layout,
                    self.key.clone(),
                    self.slice,
                )
                .into_any_element();
                let no_thumbnail = (before_thumbnail.is_none() && after_thumbnail.is_none())
                    .then(|| muted_text(copy::UASSET_NO_THUMBNAIL));
                let class = changed_text(
                    before_ready.and_then(|ready| ready.asset_class.as_deref()),
                    after_ready.and_then(|ready| ready.asset_class.as_deref()),
                    copy::UASSET_CLASS_UNKNOWN,
                );
                let engine_version = changed_text(
                    before_ready.map(|ready| ready.engine_version.as_str()),
                    after_ready.map(|ready| ready.engine_version.as_str()),
                    "",
                );
                let (added, removed) = imports_delta(
                    before_ready.map_or(&[], |ready| ready.imported_packages.as_slice()),
                    after_ready.map_or(&[], |ready| ready.imported_packages.as_slice()),
                );
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(thumbnails)
                    .children(no_thumbnail)
                    .child(
                        layout::row(layout::LOOSE)
                            .debug_selector(|| UASSET_TABLE_SELECTOR.to_owned())
                            .child(field_row(copy::UASSET_CLASS, class))
                            .child(field_row(copy::UASSET_ENGINE_VERSION, engine_version))
                            .child(field_row(copy::UASSET_IMPORTS_ADDED, added.to_string()))
                            .child(field_row(copy::UASSET_IMPORTS_REMOVED, removed.to_string())),
                    )
                    .into_any_element()
            }
        };
        layout::column(layout::COMPACT)
            .debug_selector(|| UASSET_COMPARE_SELECTOR.to_owned())
            .w_full()
            .h(px(theme::DIFF_UASSET_BLOCK_ROWS as f32 * theme::ROW_H_DENSE_PX))
            .overflow_hidden()
            .p(px(theme::SPACE_8_PX))
            .bg(rgb(theme::palette().surface))
            .child(body)
    }
}
