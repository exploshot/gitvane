use std::collections::HashSet;
use texts::Caption;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, SharedString, Window, px, rgb};
use shared_types::UassetSummaryRead;

use crate::atoms::{meta_text, muted_text, scroll_column};
use crate::copy;
use crate::element_ids::{UASSET_COMPARE_SELECTOR, UASSET_TABLE_SELECTOR, lfs_download_id};
use crate::model::{
    DiffLayout, UassetPreview, UassetReady, changed_text, safe_row_text, uasset_notice_line,
};
use crate::molecules::{LfsDownloadState, lfs_download_row};
use crate::organisms::image_compare;
use crate::organisms::image_compare::comparison;
use crate::theme;
use gpui_base::v_flex;

comparison!(UassetCompare, uasset_compare, UassetPreview);

fn classify(preview: Option<&UassetPreview>) -> (Option<&UassetReady>, Option<&UassetSummaryRead>) {
    match preview {
        Some(UassetPreview::Ready(ready)) => (Some(ready), None),
        Some(UassetPreview::Notice(notice)) => (None, Some(notice)),
        Some(UassetPreview::Loading) | None => (None, None),
    }
}

type NameList = fn(&UassetReady) -> Option<&[String]>;

const LISTS: [(::texts::Text, NameList); 3] = [
    (copy::UASSET_DEPENDENCIES, |ready| Some(&ready.imported_packages)),
    (copy::UASSET_IMPORTS, |ready| ready.imports.as_deref()),
    (copy::UASSET_EXPORTS, |ready| ready.exports.as_deref()),
];

fn names_of(ready: Option<&UassetReady>, list: NameList) -> Option<&[String]> {
    match ready {
        Some(ready) => list(ready),
        None => Some(&[]),
    }
}

fn missing_from<'a>(names: &'a [String], other: &[String]) -> Vec<&'a str> {
    let other: HashSet<&str> = other.iter().map(String::as_str).collect();
    names.iter().map(String::as_str).filter(|name| !other.contains(name)).collect()
}

fn changed_lines(names: &[&str], line: fn(&str) -> String) -> Vec<Div> {
    let shown = names.iter().take(theme::DIFF_UASSET_LISTED_LINES);
    let hidden = names.len().saturating_sub(theme::DIFF_UASSET_LISTED_LINES);
    shown
        .map(|name| meta_text(line(&safe_row_text(name))))
        .chain((hidden > 0).then(|| muted_text(copy::uasset_more_lines(hidden))))
        .collect()
}

fn list_changes(before: Option<&UassetReady>, after: Option<&UassetReady>) -> Vec<Div> {
    LISTS
        .into_iter()
        .map(|(label, list)| {
            let section = layout::column(layout::COMPACT).flex_none();
            let (Some(before), Some(after)) = (names_of(before, list), names_of(after, list))
            else {
                return section.child(muted_text(copy::uasset_list_unknown(label.as_str())));
            };
            let added = missing_from(after, before);
            let removed = missing_from(before, after);
            section
                .child(muted_text(copy::uasset_list_heading(label, added.len(), removed.len())))
                .children(changed_lines(&added, copy::uasset_added_line))
                .children(changed_lines(&removed, copy::uasset_removed_line))
        })
        .collect()
}

fn field_row(label: impl Into<Caption>, value: String) -> Div {
    let label: Caption = label.into();
    v_flex().gap_1().child(muted_text(label)).child(layout::flexible().child(value))
}

impl UassetCompare {
    fn notices(&self) -> Vec<AnyElement> {
        let sides =
            [(&self.before, &self.before_lfs, "before"), (&self.after, &self.after_lfs, "after")];
        sides
            .into_iter()
            .flat_map(|(preview, lfs, side)| {
                let line = classify(preview.as_ref())
                    .1
                    .map(|notice| muted_text(uasset_notice_line(notice)).into_any_element());
                let download = lfs.clone().map(|state| {
                    lfs_download_row(lfs_download_id(&format!("{}-{side}", self.key)), state)
                        .into_any_element()
                });
                line.into_iter().chain(download)
            })
            .collect()
    }

    fn loading(&self) -> bool {
        [&self.before, &self.after]
            .into_iter()
            .any(|side| matches!(side, Some(UassetPreview::Loading)))
    }
}

impl RenderOnce for UassetCompare {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (before_ready, before_notice) = classify(self.before.as_ref());
        let (after_ready, after_notice) = classify(self.after.as_ref());
        let notices = self.notices();
        let comparable = before_notice.is_none() && after_notice.is_none() && !self.loading();
        let body = match (before_ready, after_ready) {
            (None, None) => {
                let absent = notices.is_empty().then(|| muted_text(copy::UASSET_ABSENT.as_str()));
                v_flex().flex_1().gap_1().children(absent).children(notices).into_any_element()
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
                let changes = comparable.then(|| {
                    scroll_column(SharedString::from(format!("{}-changes", self.key)))
                        .gap_1()
                        .children(list_changes(before_ready, after_ready))
                });
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(thumbnails)
                    .children(no_thumbnail)
                    .children(notices)
                    .child(
                        layout::row(layout::LOOSE)
                            .debug_selector(|| UASSET_TABLE_SELECTOR.to_owned())
                            .child(field_row(copy::UASSET_CLASS.as_str(), class))
                            .child(field_row(copy::UASSET_ENGINE_VERSION.as_str(), engine_version)),
                    )
                    .children(changes)
                    .into_any_element()
            }
        };
        layout::column(layout::COMPACT)
            .debug_selector(|| UASSET_COMPARE_SELECTOR.to_owned())
            .w_full()
            .h(px(theme::DIFF_UASSET_BLOCK_ROWS as f32 * theme::sized(theme::ROW_H_DENSE_PX)))
            .overflow_hidden()
            .p(px(theme::SPACE_8_PX))
            .bg(rgb(theme::palette().surface))
            .child(body)
    }
}
