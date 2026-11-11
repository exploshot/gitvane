use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneHandle {
    Sidebar,
    Diff,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    handle: PaneHandle,
    pointer: f32,
    size: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneLayout {
    sidebar_width: f32,
    diff_height: f32,
    focused: bool,
    drag: Option<Drag>,
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            sidebar_width: theme::SIDEBAR_DEFAULT_WIDTH_PX,
            diff_height: theme::DIFF_DEFAULT_HEIGHT_PX,
            focused: false,
            drag: None,
        }
    }
}

impl PaneLayout {
    pub fn sidebar_width(&self) -> f32 {
        self.sidebar_width
    }

    pub fn diff_height(&self) -> f32 {
        self.diff_height
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn toggle_focus(&mut self) {
        self.focused = !self.focused;
        self.drag = None;
    }

    pub fn dragging(&self, handle: PaneHandle) -> bool {
        self.drag.is_some_and(|drag| drag.handle == handle)
    }

    pub fn begin_drag(&mut self, handle: PaneHandle, pointer: f32) {
        let size = match handle {
            PaneHandle::Sidebar => self.sidebar_width,
            PaneHandle::Diff => self.diff_height,
        };
        self.drag = Some(Drag { handle, pointer, size });
    }

    pub fn drag_to(&mut self, pointer: f32, pressed: bool) -> bool {
        let Some(drag) = self.drag else {
            return false;
        };
        if !pressed {
            self.drag = None;
            return true;
        }
        let delta = pointer - drag.pointer;
        match drag.handle {
            PaneHandle::Sidebar => {
                self.sidebar_width = (drag.size + delta)
                    .clamp(theme::SIDEBAR_MIN_WIDTH_PX, theme::SIDEBAR_MAX_WIDTH_PX)
            }
            PaneHandle::Diff => {
                self.diff_height =
                    (drag.size - delta).clamp(theme::DIFF_MIN_HEIGHT_PX, theme::DIFF_MAX_HEIGHT_PX)
            }
        }
        true
    }

    pub fn end_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }
}
