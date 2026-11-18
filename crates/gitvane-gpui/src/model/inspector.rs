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
}

impl SplitSide {
    fn bounds(self) -> (f32, f32) {
        match self {
            Self::Sidebar => (theme::SIDEBAR_MIN_WIDTH_PX, theme::SIDEBAR_MAX_WIDTH_PX),
            Self::Inspector => (theme::INSPECTOR_MIN_WIDTH_PX, theme::INSPECTOR_MAX_WIDTH_PX),
            Self::PullRequest => (theme::PR_DETAIL_MIN_WIDTH_PX, theme::PR_DETAIL_MAX_WIDTH_PX),
            Self::Diff => (theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX),
            Self::ReviewTree => (theme::REVIEW_TREE_MIN_WIDTH_PX, theme::REVIEW_TREE_MAX_WIDTH_PX),
            Self::ReviewSide => (theme::REVIEW_SIDE_MIN_WIDTH_PX, theme::REVIEW_SIDE_MAX_WIDTH_PX),
        }
    }

    pub fn default_size(self) -> f32 {
        match self {
            Self::Sidebar => theme::SIDEBAR_DEFAULT_WIDTH_PX,
            Self::Inspector => theme::INSPECTOR_DEFAULT_WIDTH_PX,
            Self::PullRequest => theme::PR_DETAIL_DEFAULT_WIDTH_PX,
            Self::Diff => theme::DIFF_DEFAULT_HEIGHT_PX,
            Self::ReviewTree => theme::REVIEW_TREE_DEFAULT_WIDTH_PX,
            Self::ReviewSide => theme::REVIEW_SIDE_DEFAULT_WIDTH_PX,
        }
    }

    pub fn axis(self) -> Axis {
        match self {
            Self::Sidebar
            | Self::Inspector
            | Self::PullRequest
            | Self::ReviewTree
            | Self::ReviewSide => Axis::Horizontal,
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
            Self::Inspector | Self::PullRequest | Self::Diff | Self::ReviewSide => -1.0,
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

    pub fn width(&self) -> f32 {
        self.width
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
