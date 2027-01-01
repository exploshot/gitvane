#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JujutsuRefusal {
    TooLarge,
    Unreadable,
    UnsupportedStore,
}

impl std::fmt::Display for JujutsuRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::TooLarge => "this Jujutsu content is too large to show",
            Self::Unreadable => "this Jujutsu repository could not be read",
            Self::UnsupportedStore => "this Jujutsu repository has a format GitVane does not know",
        })
    }
}
