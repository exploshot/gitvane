use gpui::prelude::*;
use gpui::{Svg, px, rgb, svg};
pub use gpui_kit_assets::IconName;

const ICON_SIZE_PX: f32 = 14.0;

gpui_kit_assets::icon_assets!(pub IconAssets, [
    Check, CircleCheck, CircleX, Ellipsis, File, Folder, GitBranch, House, LoaderCircle, Search,
    TriangleAlert, X,
]);

pub fn icon(name: IconName, color: u32) -> Svg {
    svg().path(name.path()).flex_none().size(px(ICON_SIZE_PX)).text_color(rgb(color))
}
