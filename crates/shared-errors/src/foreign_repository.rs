#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignRepositoryKind {
    Lore,
}

impl std::fmt::Display for ForeignRepositoryKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Lore => "Lore",
        })
    }
}
