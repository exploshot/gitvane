use super::settings::ShellPage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    Select(ShellPage),
    CloseRepository,
    Back,
    Forward,
    OpenRepository,
    ToggleTabMenu,
    DismissTabMenu,
    ToggleSourceMenu,
    DismissSourceMenu,
    OpenRemoteConnect,
    OpenClone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellHistory {
    visited: Vec<ShellPage>,
    cursor: usize,
}

impl ShellHistory {
    pub fn new(first: ShellPage) -> Self {
        Self { visited: vec![first], cursor: 0 }
    }

    pub fn record(&mut self, page: ShellPage) {
        if self.visited.get(self.cursor) == Some(&page) {
            return;
        }
        self.visited.truncate(self.cursor + 1);
        self.visited.push(page);
        self.cursor = self.visited.len() - 1;
    }

    pub fn forget(&mut self, page: ShellPage) {
        self.visited.retain(|visited| *visited != page);
        self.visited.dedup();
        self.cursor = self.visited.len().saturating_sub(1);
    }

    pub fn back(&mut self) -> Option<ShellPage> {
        let target = self.cursor.checked_sub(1)?;
        self.cursor = target;
        self.visited.get(target).copied()
    }

    pub fn forward(&mut self) -> Option<ShellPage> {
        let target = self.cursor + 1;
        let page = self.visited.get(target).copied()?;
        self.cursor = target;
        Some(page)
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.visited.len()
    }
}
