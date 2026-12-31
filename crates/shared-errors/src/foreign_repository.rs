#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignRepositoryKind {
    Lore,
    Jujutsu,
}

impl ForeignRepositoryKind {
    pub(crate) fn refusal(self, path: &std::path::Path) -> String {
        let folder = path.display();
        match self {
            Self::Lore => format!(
                "'{folder}' is a {self} repository. GitVane recognises {self} repositories but \
                 cannot read them yet: it opens Git repositories only"
            ),
            Self::Jujutsu => format!(
                "'{folder}' is a {self} repository without Git storage beside it: GitVane reads \
                 a {self} repository only when it has a .git folder too"
            ),
        }
    }
}

impl std::fmt::Display for ForeignRepositoryKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Lore => "Lore",
            Self::Jujutsu => "Jujutsu",
        })
    }
}
