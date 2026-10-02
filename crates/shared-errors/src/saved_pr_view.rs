// see NGG-324: refusals for the account-scoped saved pull request view
// mutations reached through Tauri IPC.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SavedPrViewRejection {
    #[error("saved view '{view_id}' is not owned by this provider account")]
    NotOwnedByAccount { view_id: String },
    #[error("saved view '{view_id}' is named more than once in the requested order")]
    DuplicateInOrder { view_id: String },
    #[error("the requested order names {requested} views but the account owns {owned}")]
    OrderIncomplete { requested: usize, owned: usize },
    #[error("the requested order names {requested} views but at most {limit} are addressable")]
    OrderTooLarge { requested: usize, limit: usize },
    #[error("this provider account already holds its limit of {limit} saved views")]
    AccountLimitReached { limit: usize },
}
