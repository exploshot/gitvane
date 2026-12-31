#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WebviewWireRejection {
    #[error("webview control message exceeds the channel limit")]
    MessageTooLarge,
    #[error("webview control message framing was malformed")]
    Malformed,
    #[error("webview helper protocol version {theirs} does not match {ours}")]
    VersionMismatch { ours: u16, theirs: u16 },
    #[error("webview frame slot {slot} is outside the allowed range")]
    SlotOutOfRange { slot: u8 },
    #[error("webview frame dimensions overflow the slot capacity")]
    FrameSizeOverflow,
    #[error("webview frame stride is smaller than one row of pixels")]
    FrameStrideTooSmall,
    #[error("webview input value is outside the allowed range")]
    InputOutOfRange,
    #[error("webview script content exceeds the configured limit")]
    ScriptTooLarge,
}
