use gpui::{Axis, Pixels, Point};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    Sidebar,
    Inspector,
    PullRequest,
    Diff,
    ReviewTree,
    ReviewSide,
    ReviewPreview,
}

impl SplitSide {
    fn bounds(self) -> (f32, f32) {
        match self {
            Self::Sidebar => (theme::PANE_NAV_MIN_PX, theme::PANE_NAV_MAX_PX),
            Self::Inspector => (theme::PANE_ASIDE_MIN_PX, theme::PANE_ASIDE_MAX_PX),
            Self::PullRequest => (theme::PANE_DETAIL_MIN_PX, theme::PANE_DETAIL_MAX_PX),
            Self::Diff => (theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX),
            Self::ReviewTree => (theme::REVIEW_TREE_MIN_WIDTH_PX, theme::REVIEW_TREE_MAX_WIDTH_PX),
            Self::ReviewSide => (theme::REVIEW_SIDE_MIN_WIDTH_PX, theme::REVIEW_SIDE_MAX_WIDTH_PX),
            Self::ReviewPreview => {
                (theme::REVIEW_PREVIEW_MIN_WIDTH_PX, theme::REVIEW_SIDE_MAX_WIDTH_PX)
            }
        }
    }

    pub fn default_size(self) -> f32 {
        match self {
            Self::Sidebar => theme::PANE_NAV_DEFAULT_PX,
            Self::Inspector => theme::PANE_ASIDE_DEFAULT_PX,
            Self::PullRequest => theme::PANE_DETAIL_DEFAULT_PX,
            Self::Diff => theme::DIFF_DEFAULT_HEIGHT_PX,
            Self::ReviewTree => theme::REVIEW_TREE_DEFAULT_WIDTH_PX,
            Self::ReviewSide => theme::REVIEW_SIDE_DEFAULT_WIDTH_PX,
            Self::ReviewPreview => theme::REVIEW_PREVIEW_DEFAULT_WIDTH_PX,
        }
    }

    pub fn axis(self) -> Axis {
        match self {
            Self::Sidebar
            | Self::Inspector
            | Self::PullRequest
            | Self::ReviewTree
            | Self::ReviewSide
            | Self::ReviewPreview => Axis::Horizontal,
            Self::Diff => Axis::Vertical,
        }
    }

    pub fn pointer(self, position: Point<Pixels>) -> f32 {
        match self.axis() {
            Axis::Horizontal => f32::from(position.x),
            Axis::Vertical => f32::from(position.y),
        }
    }

    fn direction(self) -> f32 {
        match self {
            Self::Sidebar | Self::ReviewTree => 1.0,
            Self::Inspector
            | Self::PullRequest
            | Self::Diff
            | Self::ReviewSide
            | Self::ReviewPreview => -1.0,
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
        (self.origin_size + self.side.direction() * (pointer - self.origin_pointer)).clamp(min, max)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitLayout {
    width: f32,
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

    pub fn width(&self) -> f32 {
        self.width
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

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }
}
