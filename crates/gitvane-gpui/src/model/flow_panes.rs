use super::inspector::{SplitDrag, SplitLayout, SplitSide};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowSection {
    Flows,
    Runs,
}

pub struct FlowPanes {
    rail: SplitLayout,
    inspector: SplitLayout,
    drag: Option<SplitDrag>,
    flows_open: bool,
    runs_open: bool,
}

impl Default for FlowPanes {
    fn default() -> Self {
        Self {
            rail: SplitLayout::new(SplitSide::Sidebar),
            inspector: SplitLayout::new(SplitSide::Inspector),
            drag: None,
            flows_open: true,
            runs_open: true,
        }
    }
}

impl FlowPanes {
    pub fn rail(&self) -> &SplitLayout {
        &self.rail
    }

    pub fn inspector(&self) -> &SplitLayout {
        &self.inspector
    }

    pub fn dragging(&self, side: SplitSide) -> bool {
        self.drag.is_some_and(|drag| drag.side() == side)
    }

    pub fn reset(&mut self, side: SplitSide) {
        if let Some(layout) = self.layout_mut(side) {
            *layout = SplitLayout::new(side);
        }
    }

    pub fn begin(&mut self, side: SplitSide, pointer: f32) {
        let Some(layout) = self.layout_mut(side) else {
            return;
        };
        let size = layout.width();
        self.drag = Some(SplitDrag::begin(side, pointer, size));
    }

    pub fn drag_to(&mut self, pointer: f32) {
        let Some(drag) = self.drag else {
            return;
        };
        if let Some(layout) = self.layout_mut(drag.side()) {
            layout.set_width(drag.size_at(pointer));
        }
    }

    fn layout_mut(&mut self, side: SplitSide) -> Option<&mut SplitLayout> {
        match side {
            SplitSide::Sidebar => Some(&mut self.rail),
            SplitSide::Inspector => Some(&mut self.inspector),
            SplitSide::PullRequest
            | SplitSide::Diff
            | SplitSide::ReviewTree
            | SplitSide::ReviewSide
            | SplitSide::ReviewPreview
            | SplitSide::Terminal => None,
        }
    }

    pub fn end(&mut self) -> bool {
        self.drag.take().is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn toggle_inspector(&mut self) {
        self.inspector.toggle();
    }

    pub fn section_open(&self, section: FlowSection) -> bool {
        match section {
            FlowSection::Flows => self.flows_open,
            FlowSection::Runs => self.runs_open,
        }
    }

    pub fn toggle_section(&mut self, section: FlowSection) {
        match section {
            FlowSection::Flows => self.flows_open = !self.flows_open,
            FlowSection::Runs => self.runs_open = !self.runs_open,
        }
    }
}
