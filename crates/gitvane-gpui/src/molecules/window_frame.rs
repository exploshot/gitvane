use gpui::prelude::*;
use gpui::{Decorations, Div, MouseButton, ResizeEdge, Tiling, Window, WindowDecorations, div, px};

use crate::shortcuts::Platform;
use crate::theme;

const EDGES: [ResizeEdge; 8] = [
    ResizeEdge::Top,
    ResizeEdge::Bottom,
    ResizeEdge::Left,
    ResizeEdge::Right,
    ResizeEdge::TopLeft,
    ResizeEdge::TopRight,
    ResizeEdge::BottomLeft,
    ResizeEdge::BottomRight,
];

pub fn decorations_for(platform: Platform) -> Option<WindowDecorations> {
    match platform {
        Platform::Mac => None,
        Platform::Other => Some(WindowDecorations::Client),
    }
}

pub fn requested_decorations() -> Option<WindowDecorations> {
    decorations_for(Platform::current())
}

fn tiled(edge: ResizeEdge, tiling: Tiling) -> bool {
    match edge {
        ResizeEdge::Top => tiling.top,
        ResizeEdge::Bottom => tiling.bottom,
        ResizeEdge::Left => tiling.left,
        ResizeEdge::Right => tiling.right,
        ResizeEdge::TopLeft => tiling.top || tiling.left,
        ResizeEdge::TopRight => tiling.top || tiling.right,
        ResizeEdge::BottomLeft => tiling.bottom || tiling.left,
        ResizeEdge::BottomRight => tiling.bottom || tiling.right,
    }
}

pub fn resize_edges(decorations: Decorations, fixed_frame: bool) -> Vec<ResizeEdge> {
    match decorations {
        Decorations::Client { tiling } if !fixed_frame => {
            EDGES.into_iter().filter(|edge| !tiled(*edge, tiling)).collect()
        }
        _ => Vec::new(),
    }
}

fn placed(edge: ResizeEdge) -> Div {
    let edge_px = px(theme::WINDOW_RESIZE_EDGE_PX);
    let corner_px = px(theme::WINDOW_RESIZE_CORNER_PX);
    let handle = div().absolute();
    match edge {
        ResizeEdge::Top => handle.top_0().left_0().w_full().h(edge_px).cursor_ns_resize(),
        ResizeEdge::Bottom => handle.bottom_0().left_0().w_full().h(edge_px).cursor_ns_resize(),
        ResizeEdge::Left => handle.top_0().left_0().h_full().w(edge_px).cursor_ew_resize(),
        ResizeEdge::Right => handle.top_0().right_0().h_full().w(edge_px).cursor_ew_resize(),
        ResizeEdge::TopLeft => handle.top_0().left_0().size(corner_px).cursor_nwse_resize(),
        ResizeEdge::TopRight => handle.top_0().right_0().size(corner_px).cursor_nesw_resize(),
        ResizeEdge::BottomLeft => handle.bottom_0().left_0().size(corner_px).cursor_nesw_resize(),
        ResizeEdge::BottomRight => handle.bottom_0().right_0().size(corner_px).cursor_nwse_resize(),
    }
}

pub fn window_resize_edges(window: &Window) -> Vec<Div> {
    let fixed_frame = window.is_maximized() || window.is_fullscreen();
    resize_edges(window.window_decorations(), fixed_frame)
        .into_iter()
        .map(|edge| {
            placed(edge).on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
        })
        .collect()
}
