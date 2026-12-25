use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum ExplainRefusal {
    #[error("commit explanations run only against a local repository; see NGG-4382")]
    RemoteWorkspaceUnsupported,
    #[error("there is nothing to explain here")]
    NothingToExplain,
    #[error("the selected commit, range or repository changed since this was asked for; ask again")]
    SelectionChanged,
}
