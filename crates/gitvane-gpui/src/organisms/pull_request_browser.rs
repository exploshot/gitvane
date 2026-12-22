use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, Stateful, div, point, px};

use crate::atoms::{ClickHandler, action_click, caps_title, scrollbar_frame, viewport_rows};
use crate::element_ids::{PR_BROWSER_ID, PR_BROWSER_LIST_ID};
use crate::model::{
    PrDensity, PullRequestRowView, RepositoryOfflineMarks, SavedAction, reveal_span,
    row_offline_texts, row_review_pending,
};
use crate::molecules::{PullRequestRowOptions, StackDisclosure, pull_request_row};
use crate::organisms::SavedHandler;
use crate::theme;

pub struct BrowserGroup<'a> {
    pub caption: Option<&'static str>,
    pub rows: Vec<&'a PullRequestRowView>,
}

pub struct PullRequestRows<'a> {
    pub offline: &'a RepositoryOfflineMarks,
    pub now_seconds: i64,
    pub query: &'a str,
    pub collapsed_stacks: &'a HashSet<String>,
    pub selected: Option<&'a str>,
    pub scroll: &'a ScrollHandle,
}

enum Entry<'a> {
    Caption(&'static str),
    Row { row: &'a PullRequestRowView, previous: Option<&'a PullRequestRowView> },
}

impl Entry<'_> {
    fn height(&self, row_px: f32) -> f32 {
        match self {
            Self::Caption(_) => theme::CAPTION_H_PX,
            Self::Row { .. } => row_px,
        }
    }
}

struct Visible {
    range: Range<usize>,
    before_px: f32,
    after_px: f32,
}

fn visible(entries: &[Entry<'_>], row_px: f32, offset_px: f32, viewport_px: f32) -> Visible {
    let overscan_px = theme::COMMIT_OVERSCAN_ROWS as f32 * row_px;
    let (low, high) = (offset_px - overscan_px, offset_px + viewport_px + overscan_px);
    let mut range = 0..0;
    let (mut before_px, mut shown_bottom_px, mut cursor_px) = (0.0, 0.0, 0.0);
    for (index, entry) in entries.iter().enumerate() {
        let bottom_px = cursor_px + entry.height(row_px);
        if bottom_px > low && cursor_px < high {
            if range.is_empty() {
                range.start = index;
                before_px = cursor_px;
            }
            range.end = index + 1;
            shown_bottom_px = bottom_px;
        }
        cursor_px = bottom_px;
    }
    Visible { range, before_px, after_px: cursor_px - shown_bottom_px }
}

fn caption(text: &'static str) -> Div {
    div().flex().flex_none().items_end().px_2().h(px(theme::CAPTION_H_PX)).child(caps_title(text))
}

fn entries<'a>(groups: &[BrowserGroup<'a>]) -> Vec<Entry<'a>> {
    groups
        .iter()
        .flat_map(|group| {
            group.caption.map(Entry::Caption).into_iter().chain(group.rows.iter().enumerate().map(
                move |(index, row)| Entry::Row {
                    row,
                    previous: index.checked_sub(1).map(|index| group.rows[index]),
                },
            ))
        })
        .collect()
}

pub fn reveal_row(groups: &[BrowserGroup<'_>], key: &str, scroll: &ScrollHandle) {
    let row_px = PrDensity::current().row_height_px();
    let mut top_px = 0.0;
    for entry in entries(groups) {
        if matches!(&entry, Entry::Row { row, .. } if row.key == key) {
            let viewport_px = viewport_rows(scroll, row_px) as f32 * row_px;
            let height_px = entry.height(row_px);
            let offset_px =
                reveal_span(top_px, height_px, viewport_px, -f32::from(scroll.offset().y));
            scroll.set_offset(point(px(0.0), px(-offset_px)));
            return;
        }
        top_px += entry.height(row_px);
    }
}

pub fn pull_request_browser(
    groups: &[BrowserGroup<'_>],
    inputs: &PullRequestRows<'_>,
    on_action: &SavedHandler,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
) -> Stateful<Div> {
    let PullRequestRows { offline, now_seconds, collapsed_stacks, selected, scroll, .. } = *inputs;
    let entries = entries(groups);
    let density = PrDensity::current();
    let row_px = density.row_height_px();
    let viewport_px = viewport_rows(scroll, row_px) as f32 * row_px;
    let shown = visible(&entries, row_px, -f32::from(scroll.offset().y), viewport_px);
    let list = div()
        .id(PR_BROWSER_LIST_ID)
        .flex()
        .flex_col()
        .child(div().flex_none().h(px(shown.before_px)))
        .children(entries[shown.range].iter().map(|entry| -> AnyElement {
            match entry {
                Entry::Caption(text) => caption(text).into_any_element(),
                Entry::Row { row, previous } => {
                    let handler = on_row(row);
                    pull_request_row(
                        row,
                        PullRequestRowOptions {
                            offline: row_offline_texts(offline, row, now_seconds),
                            review_pending: row_review_pending(offline, row),
                            stack: row.stack_led_after(*previous).map(|key| StackDisclosure {
                                collapsed: collapsed_stacks.contains(&key),
                                on_toggle: Rc::new(action_click(
                                    on_action,
                                    SavedAction::ToggleStack(key),
                                )),
                            }),
                            ..PullRequestRowOptions::dashboard(density)
                        },
                        selected == Some(row.key.as_str()),
                        move |event, window, cx| handler(event, window, cx),
                    )
                    .flex_none()
                    .into_any_element()
                }
            }
        }))
        .child(div().flex_none().h(px(shown.after_px)));
    scrollbar_frame(PR_BROWSER_ID, scroll, list)
}
