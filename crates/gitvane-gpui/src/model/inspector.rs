use gpui::{Axis, Pixels, Point};

use crate::theme;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SplitSide {
        Sidebar => (
            (theme::PANE_NAV_MIN_PX, theme::PANE_NAV_MAX_PX),
            theme::PANE_NAV_DEFAULT_PX,
            Axis::Horizontal,
            1.0,
        ),
        Inspector => (
            (theme::PANE_ASIDE_MIN_PX, theme::PANE_ASIDE_MAX_PX),
            theme::PANE_ASIDE_DEFAULT_PX,
            Axis::Horizontal,
            -1.0,
        ),
        PullRequest => (
            (theme::PANE_DETAIL_MIN_PX, theme::PANE_DETAIL_MAX_PX),
            theme::PANE_DETAIL_DEFAULT_PX,
            Axis::Horizontal,
            -1.0,
        ),
        Diff => (
            (theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX),
            theme::DIFF_DEFAULT_HEIGHT_PX,
            Axis::Vertical,
            -1.0,
        ),
        ReviewTree => (
            (theme::REVIEW_TREE_MIN_WIDTH_PX, theme::REVIEW_TREE_MAX_WIDTH_PX),
            theme::REVIEW_TREE_DEFAULT_WIDTH_PX,
            Axis::Horizontal,
            1.0,
        ),
        ReviewSide => (
            (theme::REVIEW_SIDE_MIN_WIDTH_PX, theme::REVIEW_SIDE_MAX_WIDTH_PX),
            theme::REVIEW_SIDE_DEFAULT_WIDTH_PX,
            Axis::Horizontal,
            -1.0,
        ),
        ReviewPreview => (
            (theme::REVIEW_PREVIEW_MIN_WIDTH_PX, theme::REVIEW_SIDE_MAX_WIDTH_PX),
            theme::REVIEW_PREVIEW_DEFAULT_WIDTH_PX,
            Axis::Horizontal,
            -1.0,
        ),
        Terminal => (
            (theme::TERMINAL_PANEL_MIN_PX, theme::TERMINAL_PANEL_MAX_PX),
            theme::TERMINAL_PANEL_DEFAULT_PX,
            Axis::Vertical,
            -1.0,
        ),
        CommitDock => (
            (theme::COMMIT_DOCK_MIN_PX, theme::COMMIT_DOCK_MAX_PX),
            theme::COMMIT_DOCK_DEFAULT_PX,
            Axis::Vertical,
            -1.0,
        ),
    }
    bounds: (f32, f32) = 0;
    default_size: f32 = 1;
    axis: Axis = 2;
    direction: f32 = 3;
}

impl SplitSide {
    pub fn pointer(self, position: Point<Pixels>) -> f32 {
        match self.axis() {
            Axis::Horizontal => f32::from(position.x),
            Axis::Vertical => f32::from(position.y),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitDrag {
    side: SplitSide,
    origin_pointer: f32,
    origin_size: f32,
}

impl SplitDrag {
    pub fn begin(side: SplitSide, origin_pointer: f32, origin_size: f32) -> Self {
        Self { side, origin_pointer, origin_size }
    }

    pub fn side(self) -> SplitSide {
        self.side
    }

    pub fn size_at(self, pointer: f32) -> f32 {
        let (min, max) = self.side.bounds();
        (self.origin_size + self.grown_by(pointer)).clamp(min, max)
    }

    fn grown_by(self, pointer: f32) -> f32 {
        self.side.direction() * (pointer - self.origin_pointer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitLayout {
    pub width: f32,
    collapsed: bool,
}

impl SplitLayout {
    pub fn new(side: SplitSide) -> Self {
        Self { width: side.default_size(), collapsed: false }
    }

    pub fn restored(side: SplitSide, width: f32) -> Self {
        let (min, max) = side.bounds();
        Self { width: width.clamp(min, max), collapsed: false }
    }

    pub fn fit(&self, side: SplitSide, other_pane: f32, available_width: f32) -> f32 {
        let room =
            available_width - other_pane - theme::PANE_CENTRE_MIN_PX - 2.0 * theme::SPLIT_HIT_PX;
        self.width.min(room).max(side.bounds().0)
    }

    pub fn rendered_width(&self) -> f32 {
        if self.collapsed { theme::PANE_RAIL_WIDTH_PX } else { self.width }
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn toggle(&mut self) {
        self.collapsed = !self.collapsed;
    }

    pub fn unfold(&mut self) {
        self.collapsed = false;
    }

    pub fn nudge(&mut self, side: SplitSide, grow_by: f32) {
        *self = Self::restored(side, self.width + grow_by);
    }

    pub fn follow_folding(&mut self, drag: SplitDrag, pointer: f32) -> bool {
        let grown = drag.grown_by(pointer);
        if self.collapsed {
            self.collapsed = grown < theme::SPLIT_UNFOLD_DRAG_PX;
            return self.collapsed;
        }
        let folds_below = drag.side.bounds().0 - theme::SPLIT_FOLD_SLACK_PX;
        self.collapsed = drag.origin_size + grown < folds_below;
        self.width = if self.collapsed { drag.origin_size } else { drag.size_at(pointer) };
        !self.collapsed
    }
}
