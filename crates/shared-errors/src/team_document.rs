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
    #[error("team document peer is not trusted")]
    UntrustedPeer,
    #[error("team document peer request is malformed")]
    MalformedPeerRequest,
    #[error("team document edge key is malformed")]
    MalformedEdge,
    #[error("team document edge endpoint is not a node")]
    MissingEndpoint,
    #[error("team document edge connects a node to itself")]
    SelfEdge,
}
