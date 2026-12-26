use std::path::PathBuf;

use gitvane_gpui::model::{TerminalOpenRequest, TerminalTabs};
use gitvane_terminal::GridSize;

fn request() -> TerminalOpenRequest {
    TerminalOpenRequest {
        agent_folder: Default::default(),
        directory: PathBuf::from("."),
        size: GridSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 },
        descriptor_limit: None,
        environment: Vec::new(),
        shell: Some(PathBuf::from("/bin/sh")),
    }
}

#[test]
fn turning_the_setting_off_sends_a_plain_multiline_paste_without_asking() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");

    assert!(session.paste("one\ntwo", true).expect("paste accepted").is_some());
    assert!(session.paste("one\ntwo", false).expect("paste accepted").is_none());
}

#[test]
fn invisible_characters_keep_asking_even_when_the_setting_is_off() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");

    let preview = session
        .paste("one\u{202e}two", false)
        .expect("paste accepted")
        .expect("invisible characters still ask");
    assert!(preview.invisible_char_count > 0);
}

#[test]
fn typed_multiline_text_only_drops_the_line_count_question_when_the_setting_is_off() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");

    assert!(session.send_text("one\ntwo", true).is_err());
    session.send_text("one\ntwo", false).expect("plain multiline text is accepted without asking");
    assert!(session.send_text("one\u{202e}two", false).is_err());
}
