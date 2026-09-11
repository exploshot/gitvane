#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubmoduleUrlRefusal {
    #[error("no url is declared for this submodule")]
    Missing,
    #[error("the declared url was rejected")]
    Rejected,
    #[error("the declared url uses an unsupported form")]
    UnsupportedForm,
}
