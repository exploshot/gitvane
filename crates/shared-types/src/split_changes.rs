use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::{CommitOutcome, Signature};

pub const UNKNOWN_SPLIT_BLOCK: &str = "unknown split block number";

pub const MAX_SPLIT_BLOCKS: usize = 500;
pub const MAX_SPLIT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SPLIT_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SplitBlockKind {
    Hunk,
    Binary,
    File,
    Mode,
    Rename,
    Delete,
    Untracked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitBlock {
    pub number: u32,
    pub path: String,
    pub old_path: Option<String>,
    pub kind: SplitBlockKind,
    pub additions: u32,
    pub deletions: u32,
    pub old_start: u32,
    pub new_start: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitBlocks {
    pub fingerprint: String,
    pub blocks: Vec<SplitBlock>,
}

impl SplitBlocks {
    pub fn is_valid(&self) -> bool {
        valid_fingerprint(&self.fingerprint)
            && self.blocks.len() <= MAX_SPLIT_BLOCKS
            && self.blocks.iter().enumerate().all(|(position, block)| {
                block.number as usize == position + 1
                    && !block.path.is_empty()
                    && !block.path.contains('\0')
                    && block
                        .old_path
                        .as_ref()
                        .is_none_or(|path| !path.is_empty() && !path.contains('\0'))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitCommit {
    pub message: String,
    pub blocks: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitPlan {
    pub fingerprint: String,
    pub commits: Vec<SplitCommit>,
}

impl SplitPlan {
    pub fn validate(&self) -> Result<()> {
        let mut assigned = BTreeSet::new();
        if self.commits.is_empty()
            || self.commits.len() > MAX_SPLIT_BLOCKS
            || !valid_fingerprint(&self.fingerprint)
        {
            return Err(invalid("split plan requires a fingerprint and 1 to 500 commits"));
        }
        for commit in &self.commits {
            if commit.message.trim().is_empty()
                || commit.message.contains('\0')
                || commit.message.len() > MAX_SPLIT_MESSAGE_BYTES
                || commit.blocks.is_empty()
                || commit.blocks.len() > MAX_SPLIT_BLOCKS
            {
                return Err(invalid("every split commit requires a message and blocks"));
            }
            for number in &commit.blocks {
                if *number == 0 || *number as usize > MAX_SPLIT_BLOCKS {
                    return Err(invalid(UNKNOWN_SPLIT_BLOCK));
                }
                if !assigned.insert(*number) {
                    return Err(invalid("split block number appears twice"));
                }
            }
        }
        Ok(())
    }

    pub fn validate_answer(&self, rest: &[u32], population: usize) -> Result<()> {
        self.validate()?;
        let numbers = self.commits.iter().flat_map(|commit| &commit.blocks).chain(rest);
        let mut seen = BTreeSet::new();
        for number in numbers {
            if *number == 0 || *number as usize > population {
                return Err(invalid(UNKNOWN_SPLIT_BLOCK));
            }
            if !seen.insert(*number) {
                return Err(invalid("split block number appears twice"));
            }
        }
        if seen.len() != population {
            return Err(invalid("split answer leaves a block unassigned"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitCommitRequest {
    pub plan: SplitPlan,
    pub author: Signature,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitStop {
    pub commit_number: usize,
    pub failure: crate::remote_protocol::RpcTypedFailure,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitOutcome {
    pub commits: Vec<CommitOutcome>,
    pub rest: Vec<u32>,
    pub stopped: Option<Box<SplitStop>>,
    pub hook_changed_files: bool,
    pub hook_changed_paths: Vec<String>,
    pub recovery_entry_id: String,
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn valid_fingerprint(value: &str) -> bool {
    const OID_HEX_LENGTHS: [usize; 2] = [40, 64];
    OID_HEX_LENGTHS.contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
