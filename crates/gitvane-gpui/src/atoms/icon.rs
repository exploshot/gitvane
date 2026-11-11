use gpui::prelude::*;
use gpui::{Svg, px, rgb, svg};

use crate::theme::ICON_SIZE_PX;
pub use gpui_kit_assets::IconName;

gpui_kit_assets::icon_assets!(pub IconAssets, [
    Check, ChevronDown, ChevronLeft, ChevronRight, CircleCheck, CircleX, Copy, Ellipsis, File,
    Folder, GitBranch, House, LoaderCircle, Plus, Search, Server, Settings, TriangleAlert, X,
]);

pub fn icon(name: IconName, color: u32) -> Svg {
    svg().path(name.path()).flex_none().size(px(ICON_SIZE_PX)).text_color(rgb(color))
}
