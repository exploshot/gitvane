#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralPolicy {
    Enabled,
    Disabled,
}

impl StructuralPolicy {
    pub fn from_enabled(enabled: bool) -> Self {
        if enabled { Self::Enabled } else { Self::Disabled }
    }

    pub fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}
