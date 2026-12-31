use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, WebviewWireRejection};

use crate::limits::{
    MAX_RUN_SCRIPT_BYTES, MAX_SCRIPT_CHANNEL_BYTES, MAX_SCRIPT_MESSAGE_UTF16_UNITS,
    MAX_SCRIPT_SOURCE_BYTES,
};

fn too_large() -> Error {
    Error::WebviewWire { reason: WebviewWireRejection::ScriptTooLarge }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PageScriptSource(String);

impl PageScriptSource {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PageScriptSource {
    type Error = Error;

    fn try_from(source: String) -> Result<Self> {
        if source.len() <= MAX_SCRIPT_SOURCE_BYTES { Ok(Self(source)) } else { Err(too_large()) }
    }
}

impl From<PageScriptSource> for String {
    fn from(source: PageScriptSource) -> Self {
        source.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PageScriptChannel(String);

impl PageScriptChannel {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PageScriptChannel {
    type Error = Error;

    fn try_from(channel: String) -> Result<Self> {
        let identifier = !channel.is_empty()
            && channel.len() <= MAX_SCRIPT_CHANNEL_BYTES
            && channel
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_');
        if identifier { Ok(Self(channel)) } else { Err(too_large()) }
    }
}

impl From<PageScriptChannel> for String {
    fn from(channel: PageScriptChannel) -> Self {
        channel.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32")]
pub struct PageScriptMessageLimit(u32);

impl PageScriptMessageLimit {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for PageScriptMessageLimit {
    type Error = Error;

    fn try_from(limit: u32) -> Result<Self> {
        let bounded = usize::try_from(limit)
            .is_ok_and(|limit| limit > 0 && limit <= MAX_SCRIPT_MESSAGE_UTF16_UNITS);
        if bounded { Ok(Self(limit)) } else { Err(too_large()) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageScript {
    pub source: PageScriptSource,
    pub channel: PageScriptChannel,
    pub message_limit: PageScriptMessageLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PageRunScript(String);

impl PageRunScript {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PageRunScript {
    type Error = Error;

    fn try_from(source: String) -> Result<Self> {
        if source.len() <= MAX_RUN_SCRIPT_BYTES { Ok(Self(source)) } else { Err(too_large()) }
    }
}

impl From<PageRunScript> for String {
    fn from(source: PageRunScript) -> Self {
        source.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PageScriptText(String);

impl PageScriptText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PageScriptText {
    type Error = Error;

    fn try_from(text: String) -> Result<Self> {
        if text.encode_utf16().count() <= MAX_SCRIPT_MESSAGE_UTF16_UNITS {
            Ok(Self(text))
        } else {
            Err(too_large())
        }
    }
}

impl From<PageScriptText> for String {
    fn from(text: PageScriptText) -> Self {
        text.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PageScriptMessage {
    Text { text: PageScriptText, document: u64 },
    Refused { document: u64 },
}
