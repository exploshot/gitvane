mod client;
mod environment;
mod message;
mod server;

use shared_errors::{Error, LoreRefusal};

pub use client::LoreHelper;
pub use environment::{environment, require_environment};
pub use message::{
    HELPER_PROGRAM, LoreAction, LoreCall, LoreEntry, LoreExchange, LoreOutcome, LoreProgress,
    LoreReply, LoreRequest, LoreWorkingTree, MAX_REPLY_BYTES, MAX_REQUEST_BYTES,
};
pub use server::{LoreAddress, LoreHostQuestion, LoreServer, LoreToken};

pub fn refused(refusal: LoreRefusal, detail: impl Into<String>) -> Error {
    Error::Lore { refusal, detail: detail.into() }
}
