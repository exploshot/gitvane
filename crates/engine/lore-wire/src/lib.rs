mod client;
mod environment;
mod message;

use shared_errors::{Error, LoreRefusal};

pub use client::{LoreHelper, MAX_REPLY_BYTES};
pub use environment::{environment, require_environment};
pub use message::{
    HELPER_PROGRAM, LoreAction, LoreCall, LoreEntry, LoreOutcome, LoreReply, LoreRequest,
    LoreWorkingTree, MAX_REQUEST_BYTES, decode, encode,
};

pub fn refused(refusal: LoreRefusal, detail: impl Into<String>) -> Error {
    Error::Lore { refusal, detail: detail.into() }
}
