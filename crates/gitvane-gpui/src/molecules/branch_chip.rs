use gpui::Stateful;
use gpui::prelude::*;

use crate::atoms::{TooltipExt, ref_chip};
use crate::model::RefRowKind;
use crate::theme;

pub fn identified_branch_chip(id: String, branch: (String, usize)) -> Stateful<gpui::Div> {
    let (name, color) = branch;
    let selector = id.clone();
    ref_chip(name.clone(), Some(color), RefRowKind::LocalBranch)
        .id(id)
        .debug_selector(move || selector)
        .font_family(theme::MONO_FONT_FAMILY)
        .hint(name)
}
