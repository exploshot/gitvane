#[path = "../../src/channel.rs"]
mod channel;
#[path = "../../src/environment.rs"]
mod environment;
#[path = "../../src/foreground.rs"]
mod foreground;
#[path = "../../src/guard.rs"]
mod guard;
#[path = "../../src/input.rs"]
mod input;
#[path = "../../src/keys.rs"]
mod keys;
#[path = "../../src/limits.rs"]
mod limits;
#[path = "../../src/links.rs"]
mod links;
#[path = "../../src/paste.rs"]
mod paste;
#[path = "../../src/pty.rs"]
mod pty;
#[path = "../../src/screen.rs"]
mod screen;
mod session {
    include!("../../src/session.rs");
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/unit/session.rs"));
}
#[path = "../../src/shell.rs"]
mod shell;
#[path = "../../src/snapshot.rs"]
mod snapshot;

#[path = "../guard_cases.rs"]
mod guard_cases;
#[path = "../input_tables.rs"]
mod input_tables;
#[path = "../screen_cases.rs"]
mod screen_cases;

fn size() -> session::GridSize {
    session::GridSize { columns: 200, rows: 24, cell_width: 8, cell_height: 16 }
}

fn feed(screen: &mut screen::Screen, bytes: &[u8]) {
    for chunk in bytes.chunks(limits::ADVANCE_BYTES) {
        for piece in screen.filter(chunk) {
            match piece {
                guard::FilteredPiece::Bytes(bytes) => screen.advance_bytes(&bytes),
                guard::FilteredPiece::CombiningMark(mark) => {
                    screen.advance_mark(mark);
                }
                guard::FilteredPiece::SyncBegin => screen.begin_sync(),
                guard::FilteredPiece::SyncEnd => screen.end_sync(),
            }
        }
    }
}

pub use keys::{
    KeyCode, KeyModifiers, KeyOutcome, KeyPress, KeypadKey, MouseButton, MouseEventKind,
    MouseReport, ScrollBy, SelectionChange, SelectionKind,
};
pub use limits::MAX_TABS;
pub use links::{TerminalLink, TerminalLinkKind};
pub use paste::PastePreview;
pub use screen::{FindDirection, FindHit, PaletteColor, TerminalPalette};
pub use session::{
    ClosingSession, GridSize, Session, SessionChange, SessionEndReason, SpawnRequest,
};
pub use snapshot::{
    CursorShapeKind, CursorState, ScreenSnapshot, TerminalCell, TerminalColor, TerminalModes,
    UnderlineStyle,
};
