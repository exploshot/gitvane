use super::inspector::{SplitLayout, SplitSide};
use crate::theme;

pub struct ReviewPanes {
    tree: SplitLayout,
    side: SplitLayout,
    preview: SplitLayout,
}

impl Default for ReviewPanes {
    fn default() -> Self {
        Self {
            tree: SplitLayout::new(SplitSide::ReviewTree),
            side: SplitLayout::new(SplitSide::ReviewSide),
            preview: SplitLayout::new(SplitSide::ReviewPreview),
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
            SplitSide::ReviewPreview => &self.preview,
            _ => &self.side,
        }
    }

    pub fn layout_mut(&mut self, side: SplitSide) -> &mut SplitLayout {
        match side {
            SplitSide::ReviewTree => &mut self.tree,
            SplitSide::ReviewPreview => &mut self.preview,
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
        self.side.fit(self.beside_diff(available_width), theme::REVIEW_SIDE_MIN_WIDTH_PX)
    }

    pub fn preview_width(&self, available_width: f32) -> f32 {
        let room = self.beside_diff(available_width)
            - theme::REVIEW_SIDE_MIN_WIDTH_PX
            - theme::SPLIT_HIT_PX;
        self.preview.fit(room, theme::REVIEW_PREVIEW_MIN_WIDTH_PX)
    }

    fn beside_diff(&self, available_width: f32) -> f32 {
        available_width
            - self.tree.rendered_width()
            - theme::REVIEW_DIFF_MIN_WIDTH_PX
            - 2.0 * theme::SPLIT_HIT_PX
    }
}
