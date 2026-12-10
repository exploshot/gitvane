#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TeamDocumentRejection {
    #[error("team document could not be encoded")]
    Encode,
    #[error("team document bytes could not be decoded")]
    Decode,
    #[error("team document mutation was rejected")]
    Mutation,
    #[error("team document identifier is not allowed")]
    InvalidIdentifier,
}
