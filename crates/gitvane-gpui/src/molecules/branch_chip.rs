use gpui::prelude::*;
use gpui::{SharedString, Stateful};

use crate::atoms::{TooltipExt, ref_chip};
use crate::element_ids::FOOTER_BRANCH_SELECTOR;
use crate::model::RefRowKind;
use crate::theme;

pub fn branch_chip(
    name: impl Into<SharedString>,
    default_branch: Option<&str>,
) -> Stateful<gpui::Div> {
    identified_branch_chip(FOOTER_BRANCH_SELECTOR.to_owned(), name, default_branch)
}

pub fn identified_branch_chip(
    id: String,
    name: impl Into<SharedString>,
    default_branch: Option<&str>,
) -> Stateful<gpui::Div> {
    let name = name.into();
    let selector = id.clone();
    let color = theme::branch_color_index(&name, default_branch);
    ref_chip(name.clone(), Some(color), RefRowKind::LocalBranch)
        .id(id)
        .debug_selector(move || selector.clone())
        .font_family(theme::MONO_FONT_FAMILY)
        .hint(name)
}
