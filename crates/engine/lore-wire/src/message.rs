use std::io::{BufRead, Read};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, LoreRefusal, Result};

use crate::{LoreServer, refused};

pub const HELPER_PROGRAM: &str = "gitvane-lore";
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_REPLY_BYTES: usize = 64 * 1024 * 1024;
const REQUEST_TOO_LARGE: &str = "the request names too much at once";
const REPLY_TOO_LARGE: &str = "the answer holds too much at once";
const PROTOCOL_VERSION: u16 = 3;
const NOT_AN_ANSWER: &str = "the helper stopped while it was working";
pub(crate) const LINE_END: u8 = b'\n';

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreRequest {
    version: u16,
    pub root: PathBuf,
    pub call: LoreCall,
    pub server: Option<LoreServer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreCall {
    Create { name: String },
    Status,
    Stage { paths: Vec<PathBuf> },
    Unstage { paths: Vec<PathBuf> },
    Discard { paths: Vec<PathBuf> },
    Commit { message: String, author: String },
    Fetch,
    Pull,
    Push,
    Clone { repository: String, waiting: PathBuf },
    LoadHistory { revisions: Vec<String> },
    LoadChanges { revision: String, paths: Option<Vec<String>> },
    LoadFile { revision: String, path: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreProgress {
    pub done: u64,
    pub total: u64,
    pub steps: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreExchange {
    pub branch: String,
    pub before: String,
    pub revision: String,
    pub number: u64,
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
    pub entries: Vec<LoreEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreOutcome {
    Created,
    Status(LoreWorkingTree),
    Changed,
    Committed { revision: String, number: u64 },
    Exchanged(LoreExchange),
    Loaded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoreReply {
    Working(LoreProgress),
    Done(LoreOutcome),
    Refused { refusal: LoreRefusal, detail: String },
}

impl LoreRequest {
    pub fn new(root: PathBuf, call: LoreCall) -> Self {
        Self { version: PROTOCOL_VERSION, root, call, server: None }
    }

    pub fn reaching(root: PathBuf, call: LoreCall, server: LoreServer) -> Self {
        Self { server: Some(server), ..Self::new(root, call) }
    }

    pub fn accept(self) -> Result<Self> {
        if self.version == PROTOCOL_VERSION {
            return Ok(self);
        }
        Err(refused(LoreRefusal::HelperUnavailable, "app and helper are of different versions"))
    }

    pub fn line(&self) -> Result<Vec<u8>> {
        line(self, MAX_REQUEST_BYTES, REQUEST_TOO_LARGE)
    }

    pub fn read(input: &mut impl BufRead) -> Result<Self> {
        let mut line = Vec::new();
        input
            .take(MAX_REQUEST_BYTES as u64)
            .read_until(LINE_END, &mut line)
            .map_err(|error| refused(LoreRefusal::Failed, error.to_string()))?;
        if line.len() == MAX_REQUEST_BYTES {
            return Err(refused(LoreRefusal::TooLarge, REQUEST_TOO_LARGE));
        }
        decode(&line)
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

    pub fn line(&self) -> Result<Vec<u8>> {
        match line(self, MAX_REPLY_BYTES, REPLY_TOO_LARGE) {
            Err(Error::Lore { refusal: refusal @ LoreRefusal::TooLarge, detail }) => {
                line(&Self::Refused { refusal, detail }, MAX_REPLY_BYTES, REPLY_TOO_LARGE)
            }
            line => line,
        }
    }

    pub fn outcome(self) -> Result<LoreOutcome> {
        match self {
            Self::Done(outcome) => Ok(outcome),
            Self::Refused { refusal, detail } => Err(refused(refusal, detail)),
            Self::Working(_) => Err(refused(LoreRefusal::Stopped, NOT_AN_ANSWER)),
        }
    }
}

fn line(message: &impl Serialize, limit: usize, too_large: &str) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message)
        .map_err(|error| refused(LoreRefusal::Failed, error.to_string()))?;
    line.push(LINE_END);
    if line.len() >= limit {
        return Err(refused(LoreRefusal::TooLarge, too_large));
    }
    Ok(line)
}

pub(crate) fn decode<T: DeserializeOwned>(line: &[u8]) -> Result<T> {
    serde_json::from_slice(line).map_err(|error| refused(LoreRefusal::Failed, error.to_string()))
}
