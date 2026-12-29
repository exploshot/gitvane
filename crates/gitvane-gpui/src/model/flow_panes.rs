use super::inspector::{SplitDrag, SplitLayout, SplitSide};

pub struct FlowPanes {
    rail: SplitLayout,
    drag: Option<SplitDrag>,
}

impl Default for FlowPanes {
    fn default() -> Self {
        Self { rail: SplitLayout::new(SplitSide::Sidebar), drag: None }
    }
}

impl FlowPanes {
    pub fn rail(&self) -> &SplitLayout {
        &self.rail
    }

    pub fn dragging(&self, side: SplitSide) -> bool {
        self.drag.is_some_and(|drag| drag.side() == side)
    }

    pub fn reset(&mut self) {
        self.rail = SplitLayout::new(SplitSide::Sidebar);
    }

    pub fn begin(&mut self, pointer: f32) {
        let size = self.rail.width();
        self.drag = Some(SplitDrag::begin(SplitSide::Sidebar, pointer, size));
    }

    pub fn drag_to(&mut self, pointer: f32) {
        if let Some(drag) = self.drag {
            self.rail.set_width(drag.size_at(pointer));
        }
    }

    pub fn end(&mut self) -> bool {
        self.drag.take().is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }
}
