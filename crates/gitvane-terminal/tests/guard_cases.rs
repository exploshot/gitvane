use std::time::{Duration, Instant};

use alacritty_terminal::vte::{Parser, Perform};

use crate::guard::{FilteredPiece, Guard};

#[derive(Default)]
struct Audit {
    osc: Vec<Vec<u8>>,
    text: String,
}

impl Perform for Audit {
    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
        assert!(!params.is_empty());
        self.osc.push(params[0].to_vec());
    }

    fn print(&mut self, character: char) {
        self.text.push(character);
    }
}

fn advance(guard: &mut Guard, parser: &mut Parser, audit: &mut Audit, bytes: &[u8]) -> usize {
    let pieces = guard.filter(bytes);
    let mut emitted = 0;
    for piece in pieces {
        match piece {
            FilteredPiece::Bytes(bytes) => {
                emitted += bytes.len();
                parser.advance(audit, &bytes);
            }
            FilteredPiece::CombiningMark(mark) => {
                let mut buffer = [0; 4];
                parser.advance(audit, mark.encode_utf8(&mut buffer).as_bytes());
            }
            FilteredPiece::SyncBegin | FilteredPiece::SyncEnd => {}
        }
    }
    emitted
}

#[test]
fn osc_allowlist_at_every_split_and_terminator() {
    let codes =
        [0, 1, 2, 4, 7, 8, 9, 10, 11, 12, 22, 50, 52, 99, 104, 110, 111, 112, 133, 777, 1337];
    let mut checked = 0;
    for code in codes {
        for ending in [b"\x07".as_slice(), b"\x18", b"\x1a", b"\x1b\\"] {
            let mut sequence = format!("\x1b]{code};? ").into_bytes();
            sequence.extend_from_slice(ending);
            for split in 0..=sequence.len() {
                let mut guard = Guard::new();
                let mut parser = Parser::new();
                let mut audit = Audit::default();
                advance(&mut guard, &mut parser, &mut audit, &sequence[..split]);
                advance(&mut guard, &mut parser, &mut audit, &sequence[split..]);
                let allowed = [4, 10, 11, 12, 104, 110, 111, 112].contains(&code);
                assert_eq!(audit.osc.len(), usize::from(allowed), "{code}/{split}");
                checked += 1;
            }
        }
    }
    assert!(checked > 0);
}

#[test]
fn hostile_osc_spellings_and_c1_never_reach_the_engine() {
    let sequences: &[&[u8]] = &[
        b"\x1b\x7f]52;c;payload\x07",
        b"\x1b]5\x002;c;payload\x07",
        b"\x1bPqhidden\x1b\x7f]52;c;payload\x07",
        b"\x1b]52;c;payload\x9ccontinued\x07",
        b"\x9d52;c;payload\x9c",
        b"\xc2\x9d52;c;payload\xc2\x9c",
        b"\x1b]52;c;unfinished",
        b"\x1b]2;title\x1b]52;c;payload\x18",
    ];
    let mut sequences_checked = 0;
    for sequence in sequences {
        sequences_checked += 1;
        for split in 0..=sequence.len() {
            let mut guard = Guard::new();
            let mut parser = Parser::new();
            let mut audit = Audit::default();
            advance(&mut guard, &mut parser, &mut audit, &sequence[..split]);
            advance(&mut guard, &mut parser, &mut audit, &sequence[split..]);
            assert!(audit.osc.is_empty());
        }
    }
    assert!(sequences_checked > 0);
}

#[test]
fn endless_osc_has_bounded_output_and_recovers() {
    let mut guard = Guard::new();
    let mut parser = Parser::new();
    let mut audit = Audit::default();
    advance(&mut guard, &mut parser, &mut audit, b"\x1b]4;");
    let block = [b'1'; 65_536];
    let began = Instant::now();
    let mut received = 0;
    for _ in 0..1024 {
        assert_eq!(advance(&mut guard, &mut parser, &mut audit, &block), 0);
        received += block.len();
        assert!(began.elapsed() < Duration::from_secs(30));
    }
    assert_eq!(received, 64 * 1024 * 1024);
    advance(&mut guard, &mut parser, &mut audit, b"\x07OK");
    assert!(audit.osc.is_empty());
    assert_eq!(audit.text, "OK");
}

#[test]
fn seeded_hostile_stream_is_bounded_and_obeys_allowlist() {
    let alphabet = b"\x1b][0123456789;\x00\x18\x1a\x7f\x9c\xff\x07PX_^\\?bhl";
    let mut seed = 0x4378_1234_9876_abcdu64;
    let mut guard = Guard::new();
    let mut parser = Parser::new();
    let mut audit = Audit::default();
    let began = Instant::now();
    let mut population = 0;
    let mut dispatches = 0;
    for _ in 0..4096 {
        let mut block = [0; 256];
        for byte in &mut block {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *byte = alphabet[(seed as usize) % alphabet.len()];
        }
        advance(&mut guard, &mut parser, &mut audit, &block);
        advance(&mut guard, &mut parser, &mut audit, b"\x18\x1b]4;1;?\x07");
        dispatches += audit.osc.len();
        assert!(!audit.osc.is_empty());
        assert!(audit.osc.iter().all(|code| {
            [b"4".as_slice(), b"10", b"11", b"12", b"104", b"110", b"111", b"112"]
                .contains(&code.as_slice())
        }));
        audit.osc.clear();
        audit.text.clear();
        population += block.len();
        assert!(began.elapsed() < Duration::from_secs(30));
    }
    assert_eq!(population, 1024 * 1024);
    assert!(dispatches >= 4096);
}

#[test]
fn repeat_first_parameter_and_mark_survive_intervening_controls() {
    for input in ["A\x1b[65535;1b", "A\u{301}\x1b(B\r\x1b[500b", "A\u{301}\x1b[3Cb"] {
        let mut screen = crate::screen::Screen::new(crate::size());
        crate::feed(&mut screen, input.as_bytes());
        let mut snapshot = crate::snapshot::ScreenSnapshot::default();
        screen.snapshot(&mut snapshot);
        assert_eq!(snapshot.cells.len(), 4800);
        assert!(
            snapshot
                .cells
                .iter()
                .all(|cell| cell.marks.len() <= crate::limits::MAX_COMBINING_MARKS)
        );
    }
}

#[test]
fn sync_modes_are_removed_in_order_including_combined_modes() {
    let mut guard = Guard::new();
    let pieces = guard.filter(b"before\x1b[?25;2026hinside\x1b[?2026lafter");
    assert_eq!(
        pieces,
        vec![
            FilteredPiece::Bytes(b"before\x1b[?25h".to_vec()),
            FilteredPiece::SyncBegin,
            FilteredPiece::Bytes(b"inside".to_vec()),
            FilteredPiece::SyncEnd,
            FilteredPiece::Bytes(b"after".to_vec()),
        ]
    );
}
