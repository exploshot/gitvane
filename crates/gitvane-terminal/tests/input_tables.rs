use alacritty_terminal::term::TermMode;

use crate::keys::*;

fn key(code: KeyCode, modifiers: KeyModifiers, mode: TermMode) -> Vec<u8> {
    crate::keys::encode_key(&KeyPress { code, modifiers }, &mode).unwrap()
}

#[test]
fn cursor_and_function_keys_follow_modes_and_modifiers() {
    let rows = [
        (KeyCode::Up, b"\x1b[A".as_slice(), b"\x1bOA".as_slice()),
        (KeyCode::Down, b"\x1b[B", b"\x1bOB"),
        (KeyCode::Right, b"\x1b[C", b"\x1bOC"),
        (KeyCode::Left, b"\x1b[D", b"\x1bOD"),
        (KeyCode::Home, b"\x1b[H", b"\x1bOH"),
        (KeyCode::End, b"\x1b[F", b"\x1bOF"),
    ];
    let mut rows_checked = 0;
    for (code, normal, application) in rows {
        rows_checked += 1;
        assert_eq!(key(code, KeyModifiers::default(), TermMode::empty()), normal);
        assert_eq!(key(code, KeyModifiers::default(), TermMode::APP_CURSOR), application);
    }
    assert!(rows_checked > 0);
    let functions = [
        "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1b[15~", "\x1b[17~", "\x1b[18~", "\x1b[19~",
        "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
    ];
    let mut functions_checked = 0;
    for (index, expected) in functions.iter().enumerate() {
        functions_checked += 1;
        assert_eq!(
            key(KeyCode::Function(index as u8 + 1), KeyModifiers::default(), TermMode::empty()),
            expected.as_bytes()
        );
    }
    assert!(functions_checked > 0);
    for code in 2..=8 {
        let bits = code - 1;
        let modifiers = KeyModifiers {
            shift: bits & 1 != 0,
            alt: bits & 2 != 0,
            control: bits & 4 != 0,
            command: false,
        };
        assert_eq!(
            key(KeyCode::Up, modifiers, TermMode::APP_CURSOR),
            format!("\x1b[1;{code}A").as_bytes()
        );
        assert_eq!(
            key(KeyCode::Function(1), modifiers, TermMode::empty()),
            format!("\x1b[1;{code}P").as_bytes()
        );
        assert_eq!(
            key(KeyCode::Delete, modifiers, TermMode::empty()),
            format!("\x1b[3;{code}~").as_bytes()
        );
    }
    assert_eq!(
        key(KeyCode::Function(13), KeyModifiers::default(), TermMode::empty()),
        b"\x1b[1;2P"
    );
    assert_eq!(
        key(KeyCode::Function(63), KeyModifiers::default(), TermMode::empty()),
        b"\x1b[1;4R"
    );
}

#[test]
fn command_arrows_and_backspace_edit_the_line() {
    let command = KeyModifiers { command: true, ..KeyModifiers::default() };
    for (code, byte) in [(KeyCode::Left, 1), (KeyCode::Right, 5), (KeyCode::Backspace, 21)] {
        assert_eq!(key(code, command, TermMode::APP_CURSOR), [byte]);
    }
}

#[test]
fn keypad_normal_application_and_alt_text_are_distinct() {
    let rows = [
        (KeypadKey::Enter, b'\r', b'M'),
        (KeypadKey::Add, b'+', b'k'),
        (KeypadKey::Subtract, b'-', b'm'),
        (KeypadKey::Multiply, b'*', b'j'),
        (KeypadKey::Divide, b'/', b'o'),
        (KeypadKey::Decimal, b'.', b'n'),
        (KeypadKey::Separator, b',', b'l'),
        (KeypadKey::Equal, b'=', b'X'),
    ];
    let mut rows_checked = 0;
    for (code, normal, application) in rows
        .into_iter()
        .chain((0..=9).map(|digit| (KeypadKey::Digit(digit), b'0' + digit, b'p' + digit)))
    {
        rows_checked += 1;
        assert_eq!(
            key(KeyCode::Keypad(code), KeyModifiers::default(), TermMode::empty()),
            [normal]
        );
        assert_eq!(
            key(KeyCode::Keypad(code), KeyModifiers::default(), TermMode::APP_KEYPAD),
            [0x1b, b'O', application]
        );
    }
    assert!(rows_checked > 0);
    let alt = KeyModifiers { alt: true, ..KeyModifiers::default() };
    assert_eq!(key(KeyCode::Char('é'), alt, TermMode::empty()), "\x1bé".as_bytes());
    assert_eq!(
        key(
            KeyCode::Char('c'),
            KeyModifiers { control: true, ..KeyModifiers::default() },
            TermMode::empty()
        ),
        [3]
    );
    assert_eq!(
        key(
            KeyCode::Tab,
            KeyModifiers { shift: true, ..KeyModifiers::default() },
            TermMode::empty()
        ),
        b"\x1b[Z"
    );
    assert_eq!(key(KeyCode::Enter, KeyModifiers::default(), TermMode::empty()), b"\r");
    assert_eq!(key(KeyCode::Backspace, KeyModifiers::default(), TermMode::empty()), [127]);
    assert_eq!(key(KeyCode::Escape, KeyModifiers::default(), TermMode::empty()), [27]);
    for code in [KeyCode::PageUp, KeyCode::PageDown, KeyCode::Insert] {
        assert!(!key(code, KeyModifiers::default(), TermMode::empty()).is_empty());
    }
}

#[test]
fn mouse_modes_encode_click_drag_motion_release_and_wheel() {
    let report = MouseReport {
        kind: MouseEventKind::Down,
        button: MouseButton::Left,
        column: 9,
        row: 4,
        modifiers: KeyModifiers::default(),
    };
    assert!(crate::keys::encode_mouse(report, &TermMode::empty()).is_none());
    let cases = [
        (MouseEventKind::Down, true, true, true, b"\x1b[<0;10;5M".as_slice()),
        (MouseEventKind::Up, true, true, true, b"\x1b[<0;10;5m"),
        (MouseEventKind::Drag, false, true, true, b"\x1b[<32;10;5M"),
        (MouseEventKind::Move, false, false, true, b"\x1b[<32;10;5M"),
        (MouseEventKind::ScrollUp, true, true, true, b"\x1b[<64;10;5M"),
        (MouseEventKind::ScrollDown, true, true, true, b"\x1b[<65;10;5M"),
    ];
    let mut cases_checked = 0;
    for (kind, click, drag, motion, expected) in cases {
        cases_checked += 1;
        for (mode, enabled) in [
            (TermMode::MOUSE_REPORT_CLICK, click),
            (TermMode::MOUSE_DRAG, drag),
            (TermMode::MOUSE_MOTION, motion),
        ] {
            let encoded = crate::keys::encode_mouse(
                MouseReport { kind, ..report },
                &(mode | TermMode::SGR_MOUSE),
            );
            assert_eq!(encoded.as_deref(), enabled.then_some(expected));
        }
    }
    assert!(cases_checked > 0);
    assert_eq!(
        crate::keys::encode_mouse(report, &TermMode::MOUSE_REPORT_CLICK).unwrap(),
        b"\x1b[M *%"
    );
    let control = KeyModifiers { control: true, ..KeyModifiers::default() };
    assert_eq!(
        crate::keys::encode_mouse(
            MouseReport { kind: MouseEventKind::Up, modifiers: control, ..report },
            &TermMode::MOUSE_REPORT_CLICK
        )
        .unwrap(),
        b"\x1b[M3*%"
    );
    assert!(
        crate::keys::encode_mouse(
            MouseReport { modifiers: KeyModifiers { shift: true, ..control }, ..report },
            &TermMode::MOUSE_REPORT_CLICK
        )
        .is_none()
    );
    assert!(
        crate::keys::encode_mouse(
            MouseReport { column: 223, ..report },
            &TermMode::MOUSE_REPORT_CLICK
        )
        .is_none()
    );
    for button in [MouseButton::Middle, MouseButton::Right, MouseButton::None] {
        assert!(
            crate::keys::encode_mouse(MouseReport { button, ..report }, &TermMode::MOUSE_MOTION)
                .is_some()
        );
    }
}

#[test]
fn paste_table_preserves_lines_and_blocks_embedded_terminators() {
    let cases = [
        ("a\r\nb\nc\rd", "a\rb\rc\rd", 4),
        ("\x1b[201~\0\x7f\u{85}ok", "[201~ok", 1),
        ("a\tb", "a\tb", 1),
        ("a\u{202e}b", "a\u{202e}b", 1),
    ];
    let mut cases_checked = 0;
    for (input, expected, lines) in cases {
        cases_checked += 1;
        let cleaned = crate::paste::sanitize_paste(input);
        assert_eq!(cleaned, expected);
        assert_eq!(crate::paste::encode_paste(&cleaned, false), expected.as_bytes());
        assert_eq!(
            crate::paste::encode_paste(&cleaned, true),
            format!("\x1b[200~{expected}\x1b[201~").as_bytes()
        );
        if let Some(preview) = crate::paste::needs_confirmation(&cleaned, true) {
            assert_eq!(preview.line_count, lines);
        }
    }
    assert!(cases_checked > 0);
    assert!(crate::paste::needs_confirmation("a\r", true).is_some());
    assert_eq!(crate::paste::needs_confirmation("\u{202e}", true).unwrap().invisible_char_count, 1);
    assert_eq!(crate::paste::needs_confirmation("\u{061c}", true).unwrap().invisible_char_count, 1);
    let newly_flagged = ['\u{00AD}', '\u{180E}', '\u{3164}', '\u{FE00}', '\u{E0000}'];
    let mut newly_flagged_checked = 0;
    for character in newly_flagged {
        newly_flagged_checked += 1;
        assert_eq!(
            crate::paste::needs_confirmation(&character.to_string(), true)
                .unwrap()
                .invisible_char_count,
            1,
            "{character:?}"
        );
    }
    assert_eq!(newly_flagged_checked, newly_flagged.len());
    let long_line = "x".repeat(crate::limits::MAX_PASTE_PREVIEW_CHARS + 10);
    assert!(crate::paste::needs_confirmation(&long_line, true).is_none());
    let confirmable_long_line = format!("{long_line}\ra");
    assert!(crate::paste::exceeds_preview_limit(&confirmable_long_line));
    assert!(!crate::paste::exceeds_preview_limit("short\rline"));
    let preview = crate::paste::needs_confirmation(&confirmable_long_line, true).unwrap();
    assert_eq!(preview.lines.len(), 2);
    assert_eq!(preview.lines[0].text.chars().count(), long_line.chars().count());
    let run = crate::limits::PASTE_PREVIEW_RUN_THRESHOLD + 5;
    let long_spaces = " ".repeat(run);
    let space_preview =
        crate::paste::needs_confirmation(&format!("{long_spaces}tail\ra"), true).unwrap();
    assert_eq!(space_preview.lines[0].text, format!("[{run} spaces]tail"));
    let short = crate::limits::PASTE_PREVIEW_RUN_THRESHOLD - 1;
    let short_spaces = " ".repeat(short);
    let short_preview =
        crate::paste::needs_confirmation(&format!("{short_spaces}tail\ra"), true).unwrap();
    assert_eq!(short_preview.lines[0].text, format!("{short_spaces}tail"));
    let long_tabs = "\t".repeat(run);
    let tab_preview =
        crate::paste::needs_confirmation(&format!("{long_tabs}tail\ra"), true).unwrap();
    assert_eq!(tab_preview.lines[0].text, format!("[{run} tabs]tail"));
    let long_nbsp = "\u{00A0}".repeat(run);
    let nbsp_preview =
        crate::paste::needs_confirmation(&format!("{long_nbsp}tail\ra"), true).unwrap();
    assert_eq!(nbsp_preview.lines[0].text, format!("[{run} U+00A0]tail"));
    let long_ideographic_space = "\u{3000}".repeat(run);
    let ideographic_preview =
        crate::paste::needs_confirmation(&format!("{long_ideographic_space}tail\ra"), true)
            .unwrap();
    assert_eq!(ideographic_preview.lines[0].text, format!("[{run} U+3000]tail"));
    let mixed = format!("{}x{}", " ".repeat(run), "\t".repeat(run));
    let mixed_preview = crate::paste::needs_confirmation(&format!("{mixed}tail\ra"), true).unwrap();
    assert_eq!(mixed_preview.lines[0].text, format!("[{run} spaces]x[{run} tabs]tail"));
    let alternating = " \u{00A0}\t".repeat(run);
    let alternating_preview =
        crate::paste::needs_confirmation(&format!("{alternating}tail\ra"), true).unwrap();
    assert_eq!(alternating_preview.lines[0].text, format!("[{} blanks]tail", run * 3));
}

#[test]
fn links_table_rejects_ambiguous_addresses_and_bounds_bytes() {
    use crate::links::{TerminalLinkKind, find_links};
    let cases = [
        ("https://example.test/a", true),
        ("http://example.test", true),
        ("https://known.test@other.test", false),
        ("https://éxample.test", false),
        ("https://example.test/é", false),
        ("https://", false),
        ("https://known.test@https://other.test", false),
        ("https://éhttps://example.test", false),
    ];
    let mut cases_checked = 0;
    for (input, expected) in cases {
        cases_checked += 1;
        let links = find_links(&input.chars().collect::<Vec<_>>());
        assert_eq!(
            links.iter().any(|link| matches!(link.kind, TerminalLinkKind::WebAddress(_))),
            expected,
            "{input}"
        );
        assert!(!links.iter().any(|link| matches!(link.kind, TerminalLinkKind::FilePath { .. })));
    }
    assert!(cases_checked > 0);
    let source: Vec<char> = "ABCDEF1 src/lib.rs:12:3".chars().collect();
    let links = find_links(&source);
    assert_eq!(links.len(), 2);
    assert!(matches!(&links[0].kind, TerminalLinkKind::CommitId(id) if id == "ABCDEF1"));
    assert!(
        matches!(&links[1].kind, TerminalLinkKind::FilePath { path, line: Some(12), column: Some(3) } if path == "src/lib.rs")
    );
    let long = format!("{} https://example.test", "界".repeat(crate::limits::MAX_LINK_BYTES));
    assert!(find_links(&long.chars().collect::<Vec<_>>()).is_empty());
}
