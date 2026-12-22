#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeIndexSkip {
    #[error("blob is not in the local object database")]
    Absent,
    #[error("blob is binary")]
    Binary,
    #[error("blob is {bytes} bytes, over the {limit} byte index limit")]
    Oversize { bytes: usize, limit: usize },
    #[error("parsing exceeded the time limit")]
    ParseTimeout,
    #[error("blob is not valid UTF-8")]
    NotUtf8,
    #[error("blob has syntax errors")]
    MalformedSyntax,
    #[error("blob exceeds the parse node or depth budget")]
    NodeBudget,
    #[error("syntax tree is inconsistent or a symbol name is undecodable")]
    TreeInconsistent,
    #[error("language has no symbol extraction")]
    UnsupportedLanguage,
}
