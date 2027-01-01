use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, LoreRefusal, Result};

use crate::refused;

pub const HELPER_PROGRAM: &str = "gitvane-lore";
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const PROTOCOL_VERSION: u16 = 1;
const LINE_END: u8 = b'\n';

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreRequest {
    version: u16,
    pub root: PathBuf,
    pub call: LoreCall,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreCall {
    Create { name: String },
    Status,
    Stage { paths: Vec<PathBuf> },
    Unstage { paths: Vec<PathBuf> },
    Discard { paths: Vec<PathBuf> },
    Commit { message: String, author: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreAction {
    Modified,
    Added,
    Deleted,
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreEntry {
    pub path: String,
    pub moved_from: Option<String>,
    pub action: LoreAction,
    pub folder: bool,
    pub staged: bool,
    pub conflicted: bool,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreWorkingTree {
    pub branch: Option<String>,
    pub staged_revision: Option<String>,
    pub entries: Vec<LoreEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreOutcome {
    Created,
    Status(LoreWorkingTree),
    Changed,
    Committed { revision: String, number: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreReply {
    Done(LoreOutcome),
    Refused { refusal: LoreRefusal, detail: String },
}

impl LoreRequest {
    pub fn new(root: PathBuf, call: LoreCall) -> Self {
        Self { version: PROTOCOL_VERSION, root, call }
    }

    pub fn accept(self) -> Result<Self> {
        if self.version == PROTOCOL_VERSION {
            return Ok(self);
        }
        Err(refused(LoreRefusal::HelperUnavailable, "app and helper are of different versions"))
    }
}

impl LoreReply {
    pub fn of(outcome: Result<LoreOutcome>) -> Self {
        match outcome {
            Ok(outcome) => Self::Done(outcome),
            Err(Error::Lore { refusal, detail }) => Self::Refused { refusal, detail },
            Err(error) => Self::Refused { refusal: LoreRefusal::Failed, detail: error.to_string() },
        }
    }

    pub fn outcome(self) -> Result<LoreOutcome> {
        match self {
            Self::Done(outcome) => Ok(outcome),
            Self::Refused { refusal, detail } => Err(refused(refusal, detail)),
        }
    }
}

pub fn encode(message: &impl Serialize) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message)
        .map_err(|error| refused(LoreRefusal::Failed, error.to_string()))?;
    if line.len() >= MAX_REQUEST_BYTES {
        return Err(refused(LoreRefusal::TooLarge, "the request names too much at once"));
    }
    line.push(LINE_END);
    Ok(line)
}

pub fn decode<T: DeserializeOwned>(line: &[u8]) -> Result<T> {
    serde_json::from_slice(line).map_err(|error| refused(LoreRefusal::Failed, error.to_string()))
}
