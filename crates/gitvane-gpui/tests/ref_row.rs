use std::collections::HashSet;

use gitvane_gpui::atoms::{IconName, ref_glyph};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::ref_row_selector;
use gitvane_gpui::model::{RefRowKind, RefRowView};
use gitvane_gpui::molecules::{ref_row, ref_row_fill};
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{Context, IntoElement, Render, TestAppContext, Window, div, px};

mod support;

const HOST_WIDTH_PX: f32 = 300.0;
const AHEAD: u32 = 3;
const BEHIND: u32 = 2;
const KINDS: [RefRowKind; 3] = [RefRowKind::LocalBranch, RefRowKind::RemoteBranch, RefRowKind::Tag];

fn rows() -> Vec<RefRowView> {
    KINDS
        .into_iter()
        .flat_map(|kind| {
            [true, false].map(|current| RefRowView {
                id: format!("{kind:?}-{current}"),
                kind,
                label: format!("{kind:?}"),
                current,
                ahead: AHEAD,
                behind: BEHIND,
            })
        })
        .collect()
}

struct Host {
    rows: Vec<RefRowView>,
    indented: bool,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(HOST_WIDTH_PX)).flex().flex_col().children(
            self.rows
                .iter()
                .map(|row| ref_row(row, false, self.indented, |_, _, _| {}, |_, _, _| {})),
        )
    }
}

#[test]
fn rows_are_vue_height_and_inset_in_both_indent_modes() {
    let rows = rows();
    let expected = rows.len();
    let mut measured = 0;
    for indented in [false, true] {
        let mut cx = TestAppContext::single();
        let host = Host { rows: rows.clone(), indented };
        let (_, window) = cx.add_window_view(move |_, _| host);
        support::redraw(window);
        for row in &rows {
            let bounds = support::bounds(window, ref_row_selector(&row.id)).unwrap();
            assert_eq!(f32::from(bounds.size.height), theme::REF_ROW_HEIGHT_PX);
            assert_eq!(f32::from(bounds.size.width), HOST_WIDTH_PX - 2.0 * theme::REF_ROW_INSET_PX);
            measured += 1;
        }
    }
    assert_eq!(measured, expected * 2);
    assert!(measured >= KINDS.len());
}

#[test]
fn selected_rows_fill_with_the_accent_background() {
    let rows = rows();
    let (current, other): (Vec<_>, Vec<_>) = rows.iter().partition(|row| row.current);
    assert!(!current.is_empty() && !other.is_empty());
    let accent = Some(theme::palette().accent_bg);
    for row in &rows {
        assert_eq!(ref_row_fill(row, true), accent);
    }
    for row in current {
        assert_eq!(ref_row_fill(row, false), accent);
    }
    for row in other {
        assert_eq!(ref_row_fill(row, false), None);
    }
}

#[test]
fn ref_kinds_have_distinct_glyphs() {
    let glyphs: HashSet<IconName> = KINDS.into_iter().map(ref_glyph).collect();
    assert_eq!(glyphs.len(), KINDS.len());
    assert!(glyphs.len() >= 3);
}

#[test]
fn divergence_counters_use_arrows_not_words() {
    assert_eq!(copy::ahead_arrow(AHEAD), format!("{}{AHEAD}", copy::AHEAD_ARROW));
    assert_eq!(copy::behind_arrow(BEHIND), format!("{}{BEHIND}", copy::BEHIND_ARROW));
    assert_ne!(copy::AHEAD_ARROW, copy::BEHIND_ARROW);
}
