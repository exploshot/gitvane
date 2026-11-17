#[derive(Debug, Default, Clone, Copy)]
pub struct DiffPane {
    closed: bool,
    focused: bool,
}

impl DiffPane {
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn is_expanded(&self) -> bool {
        self.focused && !self.closed
    }

    pub fn set_closed(&mut self, closed: bool) -> bool {
        let changed = self.closed != closed;
        self.closed = closed;
        self.focused &= !closed;
        changed
    }

    pub fn toggle_expanded(&mut self) {
        self.focused = !self.focused;
    }

    pub fn collapse(&mut self) -> bool {
        std::mem::replace(&mut self.focused, false)
    }
}
