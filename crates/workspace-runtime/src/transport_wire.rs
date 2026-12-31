use super::TransportOperation;
use crate::team_document_sync::TeamDocumentSyncRequest;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use shared_errors::Error;
use shared_types::{
    DeleteRemoteBranchRequest, DiffTarget, FetchRequest, MissingContents, PullRequest, PushRequest,
    SubmoduleAddRequest, SubtreeAddRequest, SubtreePullRequest, SubtreePushRequest,
};

const MAX_NAME_BYTES: usize = 255;
const MAX_REFSPEC_BYTES: usize = 1024;
const MAX_REFSPECS: usize = 256;
const INVALID_REQUEST: &str = "repository transport request exceeds its text or refspec bounds";

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", content = "parameters", rename_all = "camelCase", deny_unknown_fields)]
enum WireOperation {
    Fetch { request: FetchRequest },
    Unshallow { request: FetchRequest },
    FetchMissing { contents: MissingContents },
    UpdateSubmodule { submodule_path: String },
    AddSubmodule { request: SubmoduleAddRequest },
    Pull { request: PullRequest },
    PullWithChanges { request: PullRequest, changes: shared_types::SwitchWithChangesRequest },
    PullAbortingConflicts { request: PullRequest },
    Push { request: PushRequest },
    PushRefspec { request: shared_types::PushRefspecRequest },
    PushSubtree { request: SubtreePushRequest },
    AddSubtree { request: SubtreeAddRequest },
    PullSubtree { request: SubtreePullRequest },
    DeleteRemoteBranch { request: DeleteRemoteBranchRequest },
    RemoteTip { remote_name: String, branch_name: String },
    RemoteRefs { remote_name: String, pattern: Option<String> },
    TeamDocumentSync { request: TeamDocumentSyncRequest },
}

fn text_valid(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn missing_valid(contents: &MissingContents) -> bool {
    let revision = |value: &str| text_valid(value, MAX_REFSPEC_BYTES);
    match contents {
        MissingContents::Commit { revision: from } => revision(from),
        MissingContents::History { revision: from, path } => {
            revision(from) && path.as_deref().is_none_or(revision)
        }
        MissingContents::Diff { target } => match target {
            DiffTarget::TreeToTree { old_sha, new_sha } => revision(old_sha) && revision(new_sha),
            DiffTarget::EmptyTreeToTree { new_sha } => revision(new_sha),
            DiffTarget::TreeToWorkdir { sha } => revision(sha),
            DiffTarget::TreeToIndex { old_sha } => revision(old_sha),
            DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead => true,
        },
    }
}

pub(super) fn validate(operation: &TransportOperation) -> Result<(), Error> {
    let valid = match operation {
        TransportOperation::Fetch { request } | TransportOperation::Unshallow { request } => {
            text_valid(&request.remote_name, MAX_NAME_BYTES)
                && !request.refspecs.is_empty()
                && request.refspecs.len() <= MAX_REFSPECS
                && request.refspecs.iter().all(|value| text_valid(value, MAX_REFSPEC_BYTES))
        }
        TransportOperation::UpdateSubmodule { submodule_path } => {
            text_valid(submodule_path, MAX_REFSPEC_BYTES)
        }
        TransportOperation::AddSubmodule { request } => {
            text_valid(&request.path, MAX_REFSPEC_BYTES)
                && text_valid(&request.url, MAX_REFSPEC_BYTES)
                && request.branch.as_deref().is_none_or(|branch| text_valid(branch, MAX_NAME_BYTES))
                && request
                    .resolved_url
                    .as_deref()
                    .is_none_or(|url| text_valid(url, MAX_REFSPEC_BYTES))
        }
        TransportOperation::FetchMissing { contents } => missing_valid(contents),
        TransportOperation::Pull { request }
        | TransportOperation::PullAbortingConflicts { request }
        | TransportOperation::PullWithChanges { request, .. } => {
            request
                .expected_branch
                .as_deref()
                .is_none_or(|branch| text_valid(branch, MAX_NAME_BYTES))
                && request.target.as_ref().is_none_or(|target| {
                    text_valid(&target.remote_name, MAX_NAME_BYTES)
                        && text_valid(&target.branch_name, MAX_NAME_BYTES)
                        && git_engine::is_full_oid_hex(&target.expected_oid)
                })
        }
        TransportOperation::DeleteRemoteBranch { request } => {
            text_valid(&request.remote_name, MAX_NAME_BYTES)
                && text_valid(&request.branch_name, MAX_NAME_BYTES)
                && request
                    .expected_remote_oid
                    .as_ref()
                    .is_none_or(|oid| git_engine::is_full_oid_hex(oid))
        }
        TransportOperation::RemoteTip { remote_name, branch_name } => {
            text_valid(remote_name, MAX_NAME_BYTES) && text_valid(branch_name, MAX_NAME_BYTES)
        }
        TransportOperation::RemoteRefs { remote_name, pattern } => {
            text_valid(remote_name, MAX_NAME_BYTES)
                && pattern.as_deref().is_none_or(|pattern| text_valid(pattern, MAX_NAME_BYTES))
        }
        TransportOperation::TeamDocumentSync { request } => {
            text_valid(&request.remote_name, MAX_NAME_BYTES)
                && git_engine::validated_team_document_identifier(&request.document).is_ok()
        }
        TransportOperation::Push { request } => {
            text_valid(&request.remote_name, MAX_NAME_BYTES)
                && text_valid(&request.branch_name, MAX_NAME_BYTES)
        }
        TransportOperation::PushRefspec { request } => {
            text_valid(&request.remote_name, MAX_NAME_BYTES)
                && text_valid(&request.source_branch, MAX_NAME_BYTES)
                && text_valid(&request.destination_branch, MAX_NAME_BYTES)
                && request
                    .expected_local_oid
                    .as_ref()
                    .is_none_or(|oid| git_engine::is_full_oid_hex(oid))
                && request
                    .expected_remote_oid
                    .as_ref()
                    .is_none_or(|oid| git_engine::is_full_oid_hex(oid))
        }
        TransportOperation::AddSubtree { request } => {
            text_valid(&request.prefix, MAX_REFSPEC_BYTES)
                && text_valid(&request.remote_url, MAX_REFSPEC_BYTES)
                && text_valid(&request.git_ref, MAX_NAME_BYTES)
        }
        TransportOperation::PullSubtree { request } => {
            text_valid(&request.prefix, MAX_REFSPEC_BYTES)
                && text_valid(&request.remote_url, MAX_REFSPEC_BYTES)
                && text_valid(&request.git_ref, MAX_NAME_BYTES)
        }
        TransportOperation::PushSubtree { request } => {
            text_valid(&request.prefix, MAX_REFSPEC_BYTES)
                && text_valid(&request.remote_url, MAX_REFSPEC_BYTES)
                && text_valid(&request.git_ref, MAX_NAME_BYTES)
        }
    };
    if !valid {
        return Err(Error::Validation { reason: INVALID_REQUEST.to_owned() });
    }
    Ok(())
}

impl From<&TransportOperation> for WireOperation {
    fn from(value: &TransportOperation) -> Self {
        match value {
            TransportOperation::Fetch { request } => Self::Fetch { request: request.clone() },
            TransportOperation::Unshallow { request } => {
                Self::Unshallow { request: request.clone() }
            }
            TransportOperation::FetchMissing { contents } => {
                Self::FetchMissing { contents: contents.clone() }
            }
            TransportOperation::UpdateSubmodule { submodule_path } => {
                Self::UpdateSubmodule { submodule_path: submodule_path.clone() }
            }
            TransportOperation::AddSubmodule { request } => {
                Self::AddSubmodule { request: request.clone() }
            }
            TransportOperation::Pull { request } => Self::Pull { request: request.clone() },
            TransportOperation::PullWithChanges { request, changes } => {
                Self::PullWithChanges { request: request.clone(), changes: changes.clone() }
            }
            TransportOperation::PullAbortingConflicts { request } => {
                Self::PullAbortingConflicts { request: request.clone() }
            }
            TransportOperation::Push { request } => Self::Push { request: request.clone() },
            TransportOperation::PushRefspec { request } => {
                Self::PushRefspec { request: request.clone() }
            }
            TransportOperation::PushSubtree { request } => {
                Self::PushSubtree { request: request.clone() }
            }
            TransportOperation::AddSubtree { request } => {
                Self::AddSubtree { request: request.clone() }
            }
            TransportOperation::PullSubtree { request } => {
                Self::PullSubtree { request: request.clone() }
            }
            TransportOperation::DeleteRemoteBranch { request } => {
                Self::DeleteRemoteBranch { request: request.clone() }
            }
            TransportOperation::RemoteTip { remote_name, branch_name } => Self::RemoteTip {
                remote_name: remote_name.clone(),
                branch_name: branch_name.clone(),
            },
            TransportOperation::RemoteRefs { remote_name, pattern } => {
                Self::RemoteRefs { remote_name: remote_name.clone(), pattern: pattern.clone() }
            }
            TransportOperation::TeamDocumentSync { request } => {
                Self::TeamDocumentSync { request: request.clone() }
            }
        }
    }
}

impl Serialize for TransportOperation {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        validate(self).map_err(serde::ser::Error::custom)?;
        WireOperation::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for TransportOperation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let operation = match WireOperation::deserialize(deserializer)? {
            WireOperation::Fetch { request } => Self::Fetch { request },
            WireOperation::Unshallow { request } => Self::Unshallow { request },
            WireOperation::FetchMissing { contents } => Self::FetchMissing { contents },
            WireOperation::UpdateSubmodule { submodule_path } => {
                Self::UpdateSubmodule { submodule_path }
            }
            WireOperation::AddSubmodule { request } => Self::AddSubmodule { request },
            WireOperation::Pull { request } => Self::Pull { request },
            WireOperation::PullWithChanges { request, changes } => {
                Self::PullWithChanges { request, changes }
            }
            WireOperation::PullAbortingConflicts { request } => {
                Self::PullAbortingConflicts { request }
            }
            WireOperation::Push { request } => Self::Push { request },
            WireOperation::PushRefspec { request } => Self::PushRefspec { request },
            WireOperation::PushSubtree { request } => Self::PushSubtree { request },
            WireOperation::AddSubtree { request } => Self::AddSubtree { request },
            WireOperation::PullSubtree { request } => Self::PullSubtree { request },
            WireOperation::DeleteRemoteBranch { request } => Self::DeleteRemoteBranch { request },
            WireOperation::RemoteTip { remote_name, branch_name } => {
                Self::RemoteTip { remote_name, branch_name }
            }
            WireOperation::RemoteRefs { remote_name, pattern } => {
                Self::RemoteRefs { remote_name, pattern }
            }
            WireOperation::TeamDocumentSync { request } => Self::TeamDocumentSync { request },
        };
        validate(&operation).map_err(serde::de::Error::custom)?;
        Ok(operation)
    }
}
