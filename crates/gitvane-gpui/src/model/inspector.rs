use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    Sidebar,
    Inspector,
}

impl SplitSide {
    fn bounds(self) -> (f32, f32) {
        match self {
            Self::Sidebar => (theme::SIDEBAR_MIN_WIDTH_PX, theme::SIDEBAR_MAX_WIDTH_PX),
            Self::Inspector => (theme::INSPECTOR_MIN_WIDTH_PX, theme::INSPECTOR_MAX_WIDTH_PX),
        }
    }

    fn direction(self) -> f32 {
        match self {
            Self::Sidebar => 1.0,
            Self::Inspector => -1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitDrag {
    side: SplitSide,
    origin_x: f32,
    origin_width: f32,
}

impl SplitDrag {
    pub fn begin(side: SplitSide, origin_x: f32, origin_width: f32) -> Self {
        Self { side, origin_x, origin_width }
    }

    pub fn side(self) -> SplitSide {
        self.side
    }

    pub fn width_at(self, pointer_x: f32) -> f32 {
        let (min, max) = self.side.bounds();
        (self.origin_width + self.side.direction() * (pointer_x - self.origin_x)).clamp(min, max)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneLayout {
    width: f32,
    collapsed: bool,
}

impl PaneLayout {
    pub fn inspector() -> Self {
        Self { width: theme::INSPECTOR_DEFAULT_WIDTH_PX, collapsed: false }
    }

    pub fn sidebar() -> Self {
        Self { width: theme::SIDEBAR_DEFAULT_WIDTH_PX, collapsed: false }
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
