use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use super::panel_header::panel_frame;
use crate::atoms::{muted_text, section_title};
use crate::copy;
use crate::element_ids::{OWNERSHIP_LIST_ID, OWNERSHIP_NOTICE_SELECTOR, OWNERSHIP_PANEL_SELECTOR};
use crate::model::{OwnershipLine, OwnershipRows};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn ownership_line(line: &OwnershipLine) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .type_primary()
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(line.path.clone())))
        .child(muted_text(SharedString::from(line.detail.clone())))
}

pub fn ownership_section(rows: &OwnershipRows) -> Option<Div> {
    let body = match rows {
        OwnershipRows::Hidden => return None,
        OwnershipRows::Absent => muted_text(copy::OWNERSHIP_ABSENT).into_any_element(),
        OwnershipRows::Covered => muted_text(copy::OWNERSHIP_NO_GAPS)
            .debug_selector(|| OWNERSHIP_NOTICE_SELECTOR.to_owned())
            .into_any_element(),
        OwnershipRows::Limited(reason) => {
            muted_text(SharedString::from(format!("{} {reason}", copy::OWNERSHIP_UNAVAILABLE)))
                .into_any_element()
        }
        OwnershipRows::Gaps(lines) => div()
            .id(OWNERSHIP_LIST_ID)
            .max_h(px(theme::OWNERSHIP_LIST_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(lines.iter().map(ownership_line))
            .into_any_element(),
    };
    Some(v_flex().gap_1().child(section_title(copy::OWNERSHIP_TITLE)).child(body))
}

pub fn ownership_panel(rows: &OwnershipRows) -> Option<Div> {
    matches!(rows, OwnershipRows::Gaps(_) | OwnershipRows::Limited(_)).then_some(())?;
    ownership_section(rows).map(|section| panel_frame(OWNERSHIP_PANEL_SELECTOR).child(section))
}
