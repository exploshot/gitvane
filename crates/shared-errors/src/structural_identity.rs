#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StructuralIdentityRejection {
    #[error("region path is empty, absolute, non-canonical, or escapes the repository root")]
    PathInvalid,
    #[error("region grammar does not match the file type of its path")]
    GrammarMismatch,
    #[error("blob object id is not a canonical git object id")]
    BlobOidInvalid,
    #[error("blob exceeds the region identity size limit")]
    BlobTooLarge,
    #[error("structural source is not valid UTF-8")]
    SourceNotUtf8,
    #[error("parsed span lies outside its blob or splits a character")]
    ParseSpanInvalid,
    #[error("parsed node span is inverted, outside its parent, or splits a character")]
    NodeSpanInvalid,
    #[error("parsed node tree is empty, over budget, or orders a child before its parent")]
    NodeTreeInvalid,
    #[error("named entity has no usable name")]
    EntityNameInvalid,
    #[error("entity key has an empty or malformed kind or name")]
    EntityKeyInvalid,
    #[error("entity name matches more than one entity")]
    EntityAmbiguous,
    #[error("region byte span is inverted or lies beyond the end of its blob")]
    ByteSpanInvalid,
    #[error("region line numbers are one-based and must not start at zero")]
    LineSpanUnnumbered,
    #[error("region line span ends before it starts")]
    LineSpanInverted,
    #[error("region line span lies beyond the end of its blob")]
    LineSpanOutsideBlob,
    #[error("anchor blob belongs to a different path or grammar")]
    AnchorMismatch,
}
