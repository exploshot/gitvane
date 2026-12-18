use gitvane_gpui::copy;
use gitvane_gpui::element_ids::ref_row_selector;
use gitvane_gpui::model::{RefRowKind, RefRowView};
use gitvane_gpui::molecules::{ref_row, ref_row_highlighted};
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{Context, IntoElement, Render, TestAppContext, Window, div, px};

use crate::support;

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
                readout: None,
                tooltip: None,
                meta: None,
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
            assert_eq!(f32::from(bounds.size.height), theme::ROW_H_PX);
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
    for row in &rows {
        assert!(ref_row_highlighted(row, true));
    }
    for row in current {
        assert!(ref_row_highlighted(row, false));
    }
    for row in other {
        assert!(!ref_row_highlighted(row, false));
    }
}

#[test]
fn divergence_counters_use_the_footer_arrows() {
    assert_eq!(copy::ahead_arrow(AHEAD), format!("{}{AHEAD}", copy::AHEAD_PREFIX));
    assert_eq!(copy::behind_arrow(BEHIND), format!("{}{BEHIND}", copy::BEHIND_PREFIX));
    assert_ne!(copy::AHEAD_PREFIX, copy::BEHIND_PREFIX);
}
