#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewImageRefusal {
    Reference,
    NotApproved,
    HostNotApproved { host: String },
    NotPublic { host: String },
    SignInNeeded,
    Refused { status: u16 },
    Unreachable,
    Malformed,
    DigestMismatch,
    Architecture { architecture: String },
    TooLarge,
    TagMoved,
    TimedOut,
}

impl std::fmt::Display for PreviewImageRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Reference => formatter.write_str("the image name cannot be read"),
            Self::NotApproved => formatter.write_str("its registry hosts are not approved"),
            Self::HostNotApproved { host } => {
                write!(formatter, "the registry wants the unapproved host {host}")
            }
            Self::NotPublic { host } => {
                write!(formatter, "{host} is not a public https address")
            }
            Self::SignInNeeded => {
                formatter.write_str("it needs a sign-in, images are only fetched anonymously")
            }
            Self::Refused { status } => write!(formatter, "the registry answered {status}"),
            Self::Unreachable => formatter.write_str("the registry cannot be reached"),
            Self::Malformed => formatter.write_str("the registry answer cannot be read"),
            Self::DigestMismatch => formatter.write_str("the content does not match its digest"),
            Self::Architecture { architecture } => {
                write!(formatter, "it has no {architecture} image")
            }
            Self::TooLarge => formatter.write_str("it is over the size limit"),
            Self::TagMoved => formatter.write_str("the tag moved, approve the download again"),
            Self::TimedOut => formatter.write_str("the download took too long"),
        }
    }
}
