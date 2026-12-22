use super::inspector::{SplitLayout, SplitSide};

pub struct ReviewPanes {
    tree: SplitLayout,
    side: SplitLayout,
}

impl Default for ReviewPanes {
    fn default() -> Self {
        Self {
            tree: SplitLayout::new(SplitSide::ReviewTree),
            side: SplitLayout::new(SplitSide::ReviewSide),
        }
    }
}

impl ReviewPanes {
    pub fn tree(&self) -> &SplitLayout {
        &self.tree
    }

    pub fn side(&self) -> &SplitLayout {
        &self.side
    }

    pub fn layout(&self, side: SplitSide) -> &SplitLayout {
        match side {
            SplitSide::ReviewTree => &self.tree,
            _ => &self.side,
        }
    }

    pub fn layout_mut(&mut self, side: SplitSide) -> &mut SplitLayout {
        match side {
            SplitSide::ReviewTree => &mut self.tree,
            _ => &mut self.side,
        }
    }

    pub fn reset(&mut self, side: SplitSide) {
        *self.layout_mut(side) = SplitLayout::new(side);
    }

    pub fn toggle_tree(&mut self) {
        self.tree.toggle();
    }

    pub fn side_width(&self, available_width: f32) -> f32 {
        self.side.fit(SplitSide::ReviewSide, self.tree.rendered_width(), available_width)
    }
}
