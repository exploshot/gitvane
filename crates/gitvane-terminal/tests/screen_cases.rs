use std::time::Duration;

use crate::screen::{Screen, TerminalPalette};
use crate::snapshot::ScreenSnapshot;

#[test]
fn screen_renders_wide_emoji_selection_and_resizes() {
    let mut screen = Screen::new(crate::size());
    crate::feed(&mut screen, "界🙂X".as_bytes());
    let mut snapshot = ScreenSnapshot::default();
    screen.snapshot(&mut snapshot);
    assert_eq!(snapshot.cells.len(), 4800);
    assert_eq!(snapshot.row(0)[0].glyph, '界');
    assert!(snapshot.row(0)[1].wide_spacer);
    assert_eq!(snapshot.row(0)[2].glyph, '🙂');
    assert_eq!(snapshot.row(0)[4].glyph, 'X');
    assert_eq!(snapshot.cursor.column, 5);
    screen.select(crate::keys::SelectionChange::Start {
        kind: crate::keys::SelectionKind::Simple,
        column: 0,
        row: 0,
    });
    screen.select(crate::keys::SelectionChange::Extend { column: 4, row: 0 });
    assert_eq!(screen.selected_text().as_deref(), Some("界🙂X"));
    screen.resize(crate::session::GridSize { columns: 80, ..crate::size() });
    crate::feed(&mut screen, b"\r\nresized");
    screen.snapshot(&mut snapshot);
    assert_eq!(snapshot.cells.len(), 80 * 24);
    assert_eq!(snapshot.columns, 80);
    assert!(screen.row_chars(1).into_iter().collect::<String>().contains("resized"));
}

#[test]
fn screen_ignores_external_effects_and_accepts_safe_replies() {
    let mut screen = Screen::new(crate::size());
    crate::feed(&mut screen, b"\x1b]52;c;aGVsbG8=\x07\x1b]52;c;?\x07\x1b]2;title\x07\x1b]8;;https://other.test\x07label\x1b]8;;\x07");
    assert!(screen.take_replies().is_empty());
    assert!(screen.row_chars(0).into_iter().collect::<String>().starts_with("label"));
    assert!(screen.links_in_line(0).is_empty());
    crate::feed(&mut screen, b"\x1b[5n\x1b[6n\x1b[c\x1b[18t\x07");
    let replies = screen.take_replies();
    assert!(!replies.is_empty());
    assert!(!replies.contains(&b'\n') && !replies.contains(&b'\r'));
    assert!(replies.windows(4).any(|bytes| bytes == b"\x1b[0n"));
    assert!(screen.take_bell());
    assert!(!screen.take_bell());
}

#[test]
fn reply_queues_keep_the_64_kib_limit_and_recover_after_drain() {
    use std::os::fd::AsFd;

    let mut screen = Screen::new(crate::size());
    crate::feed(&mut screen, b"\x1b[5n");
    let reply = screen.take_replies();
    assert_eq!(reply, b"\x1b[0n");
    let capacity = crate::limits::REPLY_QUEUE_BYTES;
    let fits = capacity / reply.len();
    for _ in 0..fits + 1 {
        crate::feed(&mut screen, b"\x1b[5n");
    }
    let replies = screen.take_replies();
    assert_eq!(replies.len(), fits * reply.len());
    assert!(replies.len() <= capacity);
    assert_eq!(replies, reply.repeat(fits));
    crate::feed(&mut screen, b"\x1b[5n");
    assert_eq!(screen.take_replies(), reply);

    let mut queue = crate::input::InputQueue::default();
    queue.reply(replies.clone());
    queue.reply(reply.clone());
    queue.reply(vec![b'x'; capacity + 1]);
    queue.push(b"input").unwrap();
    let (reader, writer) = rustix::pipe::pipe().unwrap();
    for descriptor in [&reader, &writer] {
        let flags = rustix::fs::fcntl_getfl(descriptor).unwrap();
        rustix::fs::fcntl_setfl(descriptor, flags | rustix::fs::OFlags::NONBLOCK).unwrap();
    }
    let mut actual = Vec::new();
    let mut buffer = [0; 4096];
    let began = std::time::Instant::now();
    while !queue.is_empty() {
        queue.write(writer.as_fd()).unwrap();
        match rustix::io::read(&reader, &mut buffer) {
            Ok(count) => actual.extend_from_slice(&buffer[..count]),
            Err(rustix::io::Errno::AGAIN) => {}
            Err(error) => panic!("{error}"),
        }
        assert!(began.elapsed() < Duration::from_secs(10));
    }
    loop {
        match rustix::io::read(&reader, &mut buffer) {
            Ok(count) => actual.extend_from_slice(&buffer[..count]),
            Err(rustix::io::Errno::AGAIN) => break,
            Err(error) => panic!("{error}"),
        }
    }
    assert_eq!(actual, [replies, b"input".to_vec()].concat());
    queue.reply(reply.clone());
    queue.write(writer.as_fd()).unwrap();
    let count = rustix::io::read(&reader, &mut buffer).unwrap();
    assert_eq!(&buffer[..count], reply);
}

#[test]
fn palette_queries_use_theme_cube_ramp_and_program_overrides() {
    let mut screen = Screen::new(crate::size());
    let palette = TerminalPalette {
        foreground: (1, 2, 3),
        background: (4, 5, 6),
        cursor: (7, 8, 9),
        colors: [(10, 11, 12); 16],
    };
    screen.set_palette(palette);
    crate::feed(
        &mut screen,
        b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;1;?\x07\x1b]4;16;?\x07\x1b]4;255;?\x07",
    );
    let replies = String::from_utf8(screen.take_replies()).unwrap();
    assert!(replies.contains("rgb:0101/0202/0303"));
    assert!(replies.contains("rgb:0404/0505/0606"));
    assert!(replies.contains("rgb:0707/0808/0909"));
    assert!(replies.contains("rgb:0a0a/0b0b/0c0c"));
    assert!(replies.contains("rgb:0000/0000/0000"));
    assert!(replies.contains("rgb:eeee/eeee/eeee"));
    crate::feed(&mut screen, b"\x1b]11;#112233\x07\x1b]11;?\x07");
    assert!(String::from_utf8(screen.take_replies()).unwrap().contains("rgb:1111/2222/3333"));
}

#[test]
fn combining_marks_remain_bounded_in_actual_destination_cells() {
    let cases = [
        format!("a{}\x1b[65535b", "\u{301}".repeat(1000)),
        format!("a{}", "\x1b[1G\u{301}".repeat(1000)),
        format!("\x1b[?7l\x1b[200G{}", "界\u{301}".repeat(1000)),
        format!("界{}", "\u{301}".repeat(1000)),
    ];
    let mut cases_checked = 0;
    for input in cases {
        cases_checked += 1;
        let mut screen = Screen::new(crate::size());
        crate::feed(&mut screen, input.as_bytes());
        let mut snapshot = ScreenSnapshot::default();
        screen.snapshot(&mut snapshot);
        assert_eq!(snapshot.cells.len(), 4800);
        assert!(snapshot.cells.iter().any(|cell| !cell.marks.is_empty()));
        assert!(
            snapshot
                .cells
                .iter()
                .all(|cell| cell.marks.len() <= crate::limits::MAX_COMBINING_MARKS)
        );
    }
    assert!(cases_checked > 0);
}

#[test]
fn scrollback_search_keyboard_stack_and_sync_deadline_are_bounded() {
    let mut screen = Screen::new(crate::size());
    for index in 0..6000 {
        crate::feed(&mut screen, format!("row{index}\r\n").as_bytes());
    }
    assert_eq!(screen.topmost_line(), -(crate::limits::SCROLLBACK_LINES as i32));
    assert!(
        (screen.topmost_line()..=screen.bottommost_line())
            .any(|line| !screen.find_in_line("row5999", line).is_empty())
    );
    assert!(
        (screen.topmost_line()..=screen.bottommost_line())
            .all(|line| screen.find_in_line("row0 ", line).is_empty())
    );
    for _ in 0..5000 {
        crate::feed(&mut screen, b"\x1b[>1u");
    }
    screen.begin_sync();
    std::thread::sleep(crate::limits::SYNC_UPDATE_HOLD + Duration::from_millis(10));
    screen.begin_sync();
    assert!(!screen.sync_held());
    screen.end_sync();
    screen.begin_sync();
    assert!(screen.sync_held());
}

#[test]
fn an_address_wrapped_over_two_rows_is_one_link() {
    let mut screen = Screen::new(crate::session::GridSize { columns: 20, ..crate::size() });
    crate::feed(&mut screen, b"https://example.test/a/long/path");
    let address =
        crate::links::TerminalLinkKind::WebAddress("https://example.test/a/long/path".to_owned());
    for (line, columns) in [(0, (0, 20)), (1, (0, 12))] {
        let links = screen.links_in_line(line);
        let web: Vec<_> = links.iter().filter(|link| link.kind == address).collect();
        assert_eq!(web.len(), 1, "row {line}");
        assert_eq!((web[0].start_column, web[0].end_column), columns);
    }
}

#[test]
fn blank_looking_fillers_in_a_paste_are_asked_about() {
    for hidden in ['\u{115F}', '\u{1160}', '\u{2800}', '\u{FFF9}', '\u{FFFB}'] {
        let text = format!("ls{hidden}");
        assert!(crate::paste::needs_confirmation(&text, false).is_some(), "{hidden:?}");
    }
}
