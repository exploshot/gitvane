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
    #[error("team document update depends on a version this replica no longer holds")]
    OutdatedUpdate,
    #[error("team document edge key is malformed")]
    MalformedEdge,
    #[error("team document edge endpoint is not a node")]
    MissingEndpoint,
    #[error("team document edge connects a node to itself")]
    SelfEdge,
    #[error("team document schema version is newer than this build supports")]
    UnsupportedSchema,
    #[error("team document record key is malformed")]
    MalformedRecord,
    #[error("team document record refers to a parent that is not present")]
    MissingParent,
    #[error("team document bytes exceed the size limit")]
    TooLarge,
}
