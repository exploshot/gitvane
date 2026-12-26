#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error)]
pub enum TeamDocumentRejection {
    #[error("team document could not be encoded")]
    Encode,
    #[error("team document bytes could not be decoded")]
    Decode,
    #[error("team document mutation was rejected")]
    Mutation,
    #[error("team document identifier {:?} is not allowed", display_identifier(identifier))]
    InvalidIdentifier { identifier: String },
    #[error("team document update depends on a version this replica no longer holds")]
    OutdatedUpdate,
    #[error("team document peer is not trusted")]
    UntrustedPeer,
    #[error("{}", crate::copy::TEAM_DOCUMENT_NO_TRUSTED_PEER)]
    NoTrustedPeer,
    #[error("{}", crate::copy::TEAM_DOCUMENT_PEER_ADDRESS_UNAVAILABLE)]
    PeerAddressUnavailable,
    #[error("team document peer request is malformed")]
    MalformedPeerRequest,
    #[error("team document edge key is malformed")]
    MalformedEdge,
    #[error("team document edge endpoint is not a node")]
    MissingEndpoint,
    #[error("team document edge connects a node to itself")]
    SelfEdge,
    #[error("team document device key is unavailable")]
    KeyUnavailable,
    #[error("team document device key is malformed")]
    KeyMalformed,
    #[error("team document change signature is invalid")]
    SignatureInvalid,
    #[error("team document change is signed by an untrusted device")]
    UntrustedDevice,
    #[error("team document update is not signed")]
    UnsignedUpdate,
    #[error("team document change attribution is invalid")]
    InvalidAttribution,
    #[error("team document change to revert is unknown")]
    UnknownChange,
    #[error("team document change was already reverted")]
    AlreadyReverted,
    #[error("the local device is not trusted")]
    LocalDeviceNotTrusted,
    #[error("{}", crate::copy::TEAM_DOCUMENT_NOTE_NEEDS_PERSON)]
    NoNoteAuthor,
    #[error("the local device cannot be untrusted")]
    LocalDeviceUntrust,
    #[error("team document change reverts a change that is already reverted")]
    DuplicateRevert,
    #[error("team document change log moved since it was read")]
    ChangeLogMoved,
    #[error("team document edge is not present")]
    UnknownEdge,
    #[error("team document does not exist")]
    UnknownDocument,
    #[error("team document change belongs to another document")]
    DocumentMismatch,
    #[error("team document change exceeds its size limit")]
    TooLarge,
    #[error("team document holds a root container its schema does not declare")]
    UndeclaredContainer,
    #[error("team document thread is unknown")]
    UnknownThread,
    #[error("team document note is unknown")]
    UnknownNote,
    #[error("team document deletes a record that only its author may replace")]
    ForeignDeletion,
    #[error("team document schema version is newer than this build supports")]
    UnsupportedSchema,
    #[error("team document record key is malformed")]
    MalformedRecord,
    #[error("team document record refers to a parent that is not present")]
    MissingParent,
    #[error("team document thread exceeds its size limit")]
    ThreadTooLarge,
    #[error("team document thread snapshot exceeds its size limit")]
    SnapshotTooLarge,
    #[error("team document blocking task did not complete")]
    BlockingTaskFailed,
    #[error("team document ref name is not valid UTF-8")]
    NonUtf8Ref,
    #[error("team document ref does not hold exactly one document blob")]
    InvalidEntry,
    #[error("team document ref could not be read")]
    UnreadableRef,
    #[error("team document already holds this thread")]
    DuplicateThread,
    #[error("team document thread already holds this comment")]
    DuplicateComment,
    #[error("team document holds the maximum number of threads")]
    ThreadLimit,
    #[error("team document thread holds the maximum number of comments")]
    CommentLimit,
    #[error("team document comment body exceeds its size limit")]
    BodyTooLarge,
    #[error("team thread path is empty")]
    EmptyThreadPath,
    #[error("team thread body is empty")]
    EmptyThreadBody,
    #[error("team document remote name exceeds the ref segment limit once escaped")]
    RemoteNameTooLong,
    #[error("team thread line starts at 1")]
    ThreadLineZero,
    #[error("team document is not bound to the run repository")]
    OutsideRunScope,
    #[error("team document already exists")]
    DocumentExists,
    #[error(
        "team document is not this repository's alone: another repository owns or also \
         saved it, or it was saved before owners were recorded; taking it over shares the reviews of both local repositories: enable the move option \
         under Manage > Team documents, or pass --take-ownership to gv team-document \
         sync or sync-peer"
    )]
    OwnedElsewhere,
    #[error(
        "another repository holds this team document and may still exist where GitVane cannot \
         see it; confirm that its checkout is gone to move the document"
    )]
    RebindUnconfirmed,
    #[error("team document update reuses an operation id")]
    ReusedOperationId,
    #[error(
        "this version of the team document was replaced by a newer one and is no longer edited; \
         reload the review and repeat the change"
    )]
    GenerationRetired,
    #[error("team document generation ran out of reserved ids for one key's decisions")]
    GenerationLamportsExhausted,
    #[error("a team document name with this prefix is reserved for synced reviews and plans")]
    ReservedIdentifier,
    #[error(
        "GitVane is already connected with this device identity: the app, gv team-document serve \
         or gv companion serve is running; close it and try again"
    )]
    IdentityInUse,
}

impl TeamDocumentRejection {
    pub fn invalid_identifier(identifier: &str) -> Self {
        Self::InvalidIdentifier { identifier: display_identifier(identifier) }
    }
}

fn display_identifier(identifier: &str) -> String {
    const MAX_IDENTIFIER_CHARS: usize = 200;
    identifier
        .chars()
        .take(MAX_IDENTIFIER_CHARS)
        .filter(|c| !crate::stderr_tail::is_invisible(*c))
        .collect()
}
