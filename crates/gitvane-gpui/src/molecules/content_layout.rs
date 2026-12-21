use gpui::prelude::*;
use gpui::{DefiniteLength, Div, Rems, div};

pub const COMPACT: Rems = Rems(0.25);
pub const NORMAL: Rems = Rems(0.5);
pub const LOOSE: Rems = Rems(0.75);
pub const WIDE: Rems = Rems(1.0);

pub fn row(gap: impl Into<DefiniteLength> + Clone) -> Div {
    div().flex().gap(gap)
}

pub fn inline(gap: impl Into<DefiniteLength> + Clone) -> Div {
    row(gap).items_center()
}

pub fn column(gap: impl Into<DefiniteLength> + Clone) -> Div {
    row(gap).flex_col()
}

pub fn wrap(gap: impl Into<DefiniteLength> + Clone) -> Div {
    row(gap).flex_wrap()
}

pub fn flexible() -> Div {
    div().flex_1().min_w_0()
}
