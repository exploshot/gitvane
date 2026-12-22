use std::collections::HashSet;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, Div, SharedString, Window, px, rgb};

use crate::atoms::muted_text;
use crate::copy;
use crate::element_ids::{UASSET_COMPARE_SELECTOR, UASSET_TABLE_SELECTOR};
use crate::model::{DiffLayout, ImagePreview, UassetNotice, UassetPreview, UassetReady};
use crate::molecules::image_compare;
use crate::theme;
use gpui_base::v_flex;

#[derive(IntoElement)]
pub struct UassetCompare {
    before: Option<UassetPreview>,
    after: Option<UassetPreview>,
    layout: DiffLayout,
    key: SharedString,
}

pub fn uasset_compare(
    before: Option<&UassetPreview>,
    after: Option<&UassetPreview>,
    layout: DiffLayout,
    key: impl Into<SharedString>,
) -> UassetCompare {
    UassetCompare { before: before.cloned(), after: after.cloned(), layout, key: key.into() }
}

fn ready_of(preview: Option<&UassetPreview>) -> Option<&UassetReady> {
    match preview? {
        UassetPreview::Ready(ready) => Some(ready),
        UassetPreview::Notice(_) => None,
    }
}

fn notice_of(preview: Option<&UassetPreview>) -> Option<UassetNotice> {
    match preview? {
        UassetPreview::Notice(notice) => Some(*notice),
        UassetPreview::Ready(_) => None,
    }
}

fn thumbnail_of(ready: Option<&UassetReady>) -> Option<ImagePreview> {
    ready?.thumbnail.clone()
}

fn changed_text(before: Option<&str>, after: Option<&str>, empty: &'static str) -> String {
    match (before, after) {
        (Some(before), Some(after)) if before != after => {
            format!("{before}{}{after}", copy::SPACED_ARROW)
        }
        (_, Some(after)) => after.to_owned(),
        (Some(before), None) => before.to_owned(),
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

fn field_row(label: &'static str, value: String) -> Div {
    v_flex().gap_1().child(muted_text(label)).child(layout::flexible().truncate().child(value))
}

impl RenderOnce for UassetCompare {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let before_ready = ready_of(self.before.as_ref());
        let after_ready = ready_of(self.after.as_ref());
        let body = match (before_ready, after_ready) {
            (None, None) => {
                let notice = notice_of(self.after.as_ref()).or(notice_of(self.before.as_ref()));
                let line = notice.map_or(copy::UASSET_ABSENT, UassetNotice::line);
                v_flex().flex_1().child(muted_text(line)).into_any_element()
            }
            _ => {
                let before_thumbnail = thumbnail_of(before_ready);
                let after_thumbnail = thumbnail_of(after_ready);
                let thumbnails = image_compare(
                    before_thumbnail.as_ref(),
                    after_thumbnail.as_ref(),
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
