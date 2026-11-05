use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{LocalCommitOid, LocalPullRequestId, LocalRepositoryIdentity};

pub const MAX_LOCAL_CHECK_DEFINITIONS: usize = 32;
pub const BUILTIN_LOCAL_CHECK_RESULTS: usize = 4;
pub const MAX_LOCAL_CHECK_RUN_RESULTS: usize =
    MAX_LOCAL_CHECK_DEFINITIONS + BUILTIN_LOCAL_CHECK_RESULTS;
pub const MAX_LOCAL_CHECK_NAME_BYTES: usize = 128;
pub const MAX_LOCAL_CHECK_PROGRAM_BYTES: usize = 256;
pub const MAX_LOCAL_CHECK_ARGUMENTS: usize = 64;
pub const MAX_LOCAL_CHECK_ARGUMENT_BYTES: usize = 4096;
pub const MAX_LOCAL_CHECK_TIMEOUT_SECS: u64 = 3600;
pub const MAX_LOCAL_CHECK_OUTPUT_BYTES: usize = 64 * 1024;
pub const MAX_LOCAL_CHECK_FAILURE_REASON_BYTES: usize = 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct LocalCheckDefinition {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalCheckStatus {
    Passed,
    Failed {
        #[serde(rename = "exitCode")]
        exit_code: i32,
    },
    TeardownFailed {
        #[serde(rename = "exitCode")]
        exit_code: i32,
        #[serde(rename = "sessionId")]
        session_id: shared_errors::MicroVmSessionId,
        residue: Vec<shared_errors::TeardownResidue>,
    },
    TimedOut,
    Unavailable {
        reason: String,
    },
    LaunchFailed {
        reason: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct LocalCheckResult {
    pub name: String,
    pub status: LocalCheckStatus,
    pub output_excerpt: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalCheckVerdict {
    NotRun,
    Green,
    Red { failed: Vec<String> },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct LocalCheckRun {
    pub head_oid: LocalCommitOid,
    pub started_at: i64,
    pub finished_at: i64,
    pub checks: Vec<LocalCheckResult>,
    pub verdict: LocalCheckVerdict,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ListLocalCheckDefinitionsRequest {
    pub repository_path: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct PutLocalCheckDefinitionRequest {
    pub repository_path: String,
    pub definition: LocalCheckDefinition,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct RemoveLocalCheckDefinitionRequest {
    pub repository_path: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct RunLocalChecksRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub expected_head_oid: LocalCommitOid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(deny_unknown_fields)]
pub struct GetLatestLocalCheckRunRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub head_oid: LocalCommitOid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum RunLocalChecksOutcome {
    Started { run: LocalCheckRun },
    Refused { reason: LocalCheckRunRefusal },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalCheckRunRefusal {
    Missing,
    NotOpen,
    VmUnavailable,
    GuestTaskUnsupported,
    HeadMoved {
        #[serde(rename = "observedHeadOid")]
        observed_head_oid: LocalCommitOid,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalCheckRunKey {
    pub repository_identity: LocalRepositoryIdentity,
    pub pull_request_id: LocalPullRequestId,
    pub head_oid: LocalCommitOid,
}
