#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoreRefusal {
    NotOnThisComputer,
    SharedStore,
    TooLarge,
    Unreadable,
}

impl std::fmt::Display for LoreRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotOnThisComputer => "this Lore content is not on this computer",
            Self::SharedStore => "this Lore repository keeps its content in a shared store",
            Self::TooLarge => "this Lore content is too large to show",
            Self::Unreadable => "this Lore repository could not be read",
        })
    }
}
