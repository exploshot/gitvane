use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{LocalCommitOid, LocalPullRequestId};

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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalCheckDefinition {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalCheckResult {
    pub name: String,
    pub status: LocalCheckStatus,
    pub output_excerpt: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum LocalCheckVerdict {
    NotRun,
    Green,
    Red { failed: Vec<String> },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalCheckRun {
    pub head_oid: LocalCommitOid,
    pub started_at: i64,
    pub finished_at: i64,
    pub checks: Vec<LocalCheckResult>,
    pub verdict: LocalCheckVerdict,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListLocalCheckDefinitionsRequest {
    pub repository_path: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PutLocalCheckDefinitionRequest {
    pub repository_path: String,
    pub definition: LocalCheckDefinition,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveLocalCheckDefinitionRequest {
    pub repository_path: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunLocalChecksRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub expected_head_oid: LocalCommitOid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GetLatestLocalCheckRunRequest {
    pub repository_path: String,
    pub id: LocalPullRequestId,
    pub head_oid: LocalCommitOid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum RunLocalChecksOutcome {
    Started { run: LocalCheckRun },
    Refused { reason: LocalCheckRunRefusal },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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

const STATUS_PASSED: &str = "passed";
const STATUS_FAILED: &str = "failed with exit code";
const STATUS_TEARDOWN_FAILED: &str = "teardown failed with exit code";
const STATUS_TIMED_OUT: &str = "timed out";
const STATUS_UNAVAILABLE: &str = "unavailable: ";
const STATUS_LAUNCH_FAILED: &str = "launch failed: ";
const VERDICT_NOT_RUN: &str = "not run";
const VERDICT_GREEN: &str = "green";
const VERDICT_RED: &str = "red: ";
const REFUSAL_MISSING: &str = "local checks are missing";
const REFUSAL_NOT_OPEN: &str = "the local pull request is not open";
const REFUSAL_VM_UNAVAILABLE: &str = "the check VM is unavailable";
const REFUSAL_GUEST_TASK_UNSUPPORTED: &str = "the guest does not support check tasks";
const REFUSAL_HEAD_MOVED: &str = "the head moved to ";

impl fmt::Display for LocalCheckStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Passed => formatter.write_str(STATUS_PASSED),
            Self::Failed { exit_code } => write!(formatter, "{STATUS_FAILED} {exit_code}"),
            Self::TeardownFailed { exit_code, .. } => {
                write!(formatter, "{STATUS_TEARDOWN_FAILED} {exit_code}")
            }
            Self::TimedOut => formatter.write_str(STATUS_TIMED_OUT),
            Self::Unavailable { reason } => write!(formatter, "{STATUS_UNAVAILABLE}{reason}"),
            Self::LaunchFailed { reason } => write!(formatter, "{STATUS_LAUNCH_FAILED}{reason}"),
        }
    }
}

impl fmt::Display for LocalCheckVerdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRun => formatter.write_str(VERDICT_NOT_RUN),
            Self::Green => formatter.write_str(VERDICT_GREEN),
            Self::Red { failed } => write!(formatter, "{VERDICT_RED}{}", failed.join(", ")),
        }
    }
}

impl fmt::Display for LocalCheckRunRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => formatter.write_str(REFUSAL_MISSING),
            Self::NotOpen => formatter.write_str(REFUSAL_NOT_OPEN),
            Self::VmUnavailable => formatter.write_str(REFUSAL_VM_UNAVAILABLE),
            Self::GuestTaskUnsupported => formatter.write_str(REFUSAL_GUEST_TASK_UNSUPPORTED),
            Self::HeadMoved { observed_head_oid } => {
                write!(formatter, "{REFUSAL_HEAD_MOVED}{}", observed_head_oid.as_str())
            }
        }
    }
}
