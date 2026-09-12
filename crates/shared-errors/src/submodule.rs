#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubmoduleUrlRefusal {
    #[error("no url is declared for this submodule")]
    Missing,
    #[error("the declared url was rejected")]
    Rejected,
    #[error("the declared url uses an unsupported form")]
    UnsupportedForm,
}

// see NGG-193: removal refusals, distinct from the url refusals above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubmoduleRemovalRefusal {
    #[error(".gitmodules has no section for this submodule")]
    GitmodulesSectionMissing,
}
