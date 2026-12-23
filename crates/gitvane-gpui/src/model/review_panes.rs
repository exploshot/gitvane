use super::inspector::{SplitLayout, SplitSide};
use crate::theme;

pub struct ReviewPanes {
    tree: SplitLayout,
    side: SplitLayout,
    preview: SplitLayout,
    tree_width_known: bool,
    side_width_known: bool,
}

impl Default for ReviewPanes {
    fn default() -> Self {
        Self {
            tree: SplitLayout::new(SplitSide::ReviewTree),
            side: SplitLayout::new(SplitSide::ReviewSide),
            preview: SplitLayout::new(SplitSide::ReviewPreview),
            tree_width_known: false,
            side_width_known: false,
        }
    }
}

impl ReviewPanes {
    pub fn restore(&mut self, saved: store::SavedPaneWidths) {
        if !self.tree_width_known {
            self.tree.set_width(SplitLayout::restored(SplitSide::ReviewTree, saved.nav).width());
            self.tree_width_known = true;
        }
        if !self.side_width_known {
            self.side.set_width(SplitLayout::restored(SplitSide::ReviewSide, saved.detail).width());
            self.side_width_known = true;
        }
    }

    pub fn tree(&self) -> &SplitLayout {
        &self.tree
    }

    pub fn side(&self) -> &SplitLayout {
        &self.side
    }

    pub fn layout(&self, side: SplitSide) -> &SplitLayout {
        match side {
            SplitSide::ReviewTree => &self.tree,
            SplitSide::ReviewPreview => &self.preview,
            _ => &self.side,
        }
    }

    pub fn layout_mut(&mut self, side: SplitSide) -> &mut SplitLayout {
        match side {
            SplitSide::ReviewTree => {
                self.tree_width_known = true;
                &mut self.tree
            }
            SplitSide::ReviewPreview => &mut self.preview,
            _ => {
                self.side_width_known = true;
                &mut self.side
            }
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

    pub fn preview_width(&self, available_width: f32) -> f32 {
        let others =
            self.tree.rendered_width() + theme::REVIEW_SIDE_MIN_WIDTH_PX + theme::SPLIT_HIT_PX;
        self.preview.fit(SplitSide::ReviewPreview, others, available_width)
    }
}
