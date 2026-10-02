#[derive(Debug, thiserror::Error)]
pub enum SshConfigError {
    #[error("ssh config home directory could not be resolved from the environment")]
    HomeUnresolved,
    #[error("ssh config could not be read: {source}")]
    Unreadable {
        #[source]
        source: std::io::Error,
    },
    #[error("ssh config is not a regular file")]
    NonRegularFile,
    #[error("ssh config exceeds its {maximum}-byte size limit")]
    TooLarge { maximum: usize },
    #[error("ssh config line {line} exceeds its {maximum}-byte length limit")]
    LineTooLong { line: usize, maximum: usize },
    #[error("ssh config declares more than {maximum} hosts")]
    TooManyHosts { maximum: usize },
    #[error("ssh config line {line} is malformed: {reason}")]
    Malformed { line: usize, reason: &'static str },
    #[error("ssh config include at line {line} exceeds the include depth limit of {maximum}")]
    IncludeDepthExceeded { line: usize, maximum: usize },
    #[error("ssh config include at line {line} forms an include cycle")]
    IncludeCycle { line: usize },
    #[error("ssh config includes more files than the {maximum} limit")]
    TooManyIncludes { maximum: usize },
    #[error("ssh config include at line {line} resolves outside the user's ssh directory")]
    IncludeEscapesSshDirectory { line: usize },
}
