use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum ExplainRefusal {
    #[error("commit explanations run only against a local repository")]
    RemoteWorkspaceUnsupported,
    #[error("there is nothing to explain here")]
    NothingToExplain,
    #[error("the selected commit, range or repository changed since this was asked for; ask again")]
    SelectionChanged,
    #[error("this range mixes unrelated history and cannot be explained as one change")]
    RangeNotExpressible,
    #[error("there is nothing to send, every change was left out: {files}")]
    EverythingLeftOut { files: String },
}
