use unicode_width::UnicodeWidthChar;

use crate::limits::{MAX_OSC_BYTES, MAX_REPEAT, MAX_SCROLL_LINES};

const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1A;
const ESC: u8 = 0x1B;
const ALLOWED_OSC_CODES: [u32; 8] = [4, 10, 11, 12, 104, 110, 111, 112];
const SYNC_UPDATE_MODE: u32 = 2026;
const REPLACEMENT: &[u8] = "\u{fffd}".as_bytes();

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Csi,
    Osc,
    IgnoredString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilteredPiece {
    Bytes(Vec<u8>),
    CombiningMark(char),
    SyncBegin,
    SyncEnd,
}

pub(crate) struct Guard {
    state: State,
    body: Vec<u8>,
    overflowed: bool,
    pending_utf8: Vec<u8>,
    last_was_mark: bool,
}

impl Guard {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Ground,
            body: Vec::new(),
            overflowed: false,
            pending_utf8: Vec::new(),
            last_was_mark: false,
        }
    }

    pub(crate) fn filter(&mut self, input: &[u8]) -> Vec<FilteredPiece> {
        let mut pieces = Vec::new();
        let mut current = Vec::new();
        for &byte in input {
            if byte == ESC {
                if self.state == State::Osc {
                    self.finish_osc(&mut current);
                }
                if !self.pending_utf8.is_empty() {
                    current.extend_from_slice(REPLACEMENT);
                    self.pending_utf8.clear();
                }
                self.start(State::Escape);
                continue;
            }
            match self.state {
                State::Ground => self.ground_byte(byte, &mut pieces, &mut current),
                State::Escape => self.escape_byte(byte, &mut current),
                State::Csi => self.csi_byte(byte, &mut pieces, &mut current),
                State::Osc => self.osc_byte(byte, &mut current),
                State::IgnoredString => {
                    if matches!(byte, CAN | SUB) {
                        self.state = State::Ground;
                    }
                }
            }
        }
        Self::flush(&mut pieces, &mut current);
        pieces
    }

    fn flush(pieces: &mut Vec<FilteredPiece>, current: &mut Vec<u8>) {
        if !current.is_empty() {
            pieces.push(FilteredPiece::Bytes(std::mem::take(current)));
        }
    }

    fn start(&mut self, state: State) {
        self.body.clear();
        self.overflowed = false;
        self.state = state;
    }

    fn collect(&mut self, byte: u8) {
        if self.body.len() < MAX_OSC_BYTES {
            self.body.push(byte);
        } else {
            self.overflowed = true;
        }
    }

    fn ground_byte(&mut self, byte: u8, pieces: &mut Vec<FilteredPiece>, current: &mut Vec<u8>) {
        if !self.pending_utf8.is_empty() {
            if !(0x80..=0xbf).contains(&byte) {
                current.extend_from_slice(REPLACEMENT);
                self.pending_utf8.clear();
            } else {
                self.pending_utf8.push(byte);
                match std::str::from_utf8(&self.pending_utf8) {
                    Ok(text) => {
                        if let Some(character) = text.chars().next() {
                            self.character(character, pieces, current);
                        }
                        self.pending_utf8.clear();
                    }
                    Err(error) if error.error_len().is_none() => {}
                    Err(_) => {
                        current.extend_from_slice(REPLACEMENT);
                        self.pending_utf8.clear();
                        self.last_was_mark = false;
                    }
                }
                return;
            }
        }
        match byte {
            0xc2..=0xf4 => self.pending_utf8.push(byte),
            0x80..=0x9f => {}
            0xa0..=0xff => {
                current.extend_from_slice(REPLACEMENT);
                self.last_was_mark = false;
            }
            _ => {
                if byte.is_ascii_graphic() || byte == b' ' {
                    self.last_was_mark = false;
                }
                current.push(byte);
            }
        }
    }

    fn character(
        &mut self,
        character: char,
        pieces: &mut Vec<FilteredPiece>,
        current: &mut Vec<u8>,
    ) {
        if character.is_control() {
            return;
        }
        self.last_was_mark = UnicodeWidthChar::width(character) == Some(0);
        if self.last_was_mark {
            Self::flush(pieces, current);
            pieces.push(FilteredPiece::CombiningMark(character));
        } else {
            let mut buffer = [0; 4];
            current.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
        }
    }

    fn escape_byte(&mut self, byte: u8, current: &mut Vec<u8>) {
        match byte {
            CAN | SUB => self.state = State::Ground,
            0x00..=0x1f | 0x7f..=0xff => {}
            0x20..=0x2f => self.collect(byte),
            b']' if self.body.is_empty() => self.start(State::Osc),
            b'[' if self.body.is_empty() => self.start(State::Csi),
            b'P' | b'X' | b'^' | b'_' if self.body.is_empty() => self.start(State::IgnoredString),
            _ => {
                if !self.overflowed {
                    current.push(ESC);
                    current.extend_from_slice(&self.body);
                    current.push(byte);
                }
                self.state = State::Ground;
            }
        }
    }

    fn csi_byte(&mut self, byte: u8, pieces: &mut Vec<FilteredPiece>, current: &mut Vec<u8>) {
        match byte {
            CAN | SUB => self.state = State::Ground,
            0x00..=0x1f => current.push(byte),
            0x20..=0x3f => self.collect(byte),
            0x40..=0x7e => {
                self.finish_csi(byte, pieces, current);
                self.state = State::Ground;
            }
            0x7f => {}
            _ => self.state = State::Ground,
        }
    }

    fn finish_csi(&self, final_byte: u8, pieces: &mut Vec<FilteredPiece>, current: &mut Vec<u8>) {
        if self.overflowed {
            return;
        }
        let first = self.body.split(|byte| matches!(byte, b';' | b':')).next();
        let repeat = first.and_then(decimal);
        if final_byte == b'b'
            && (self.last_was_mark || repeat.is_some_and(|count| count > u32::from(MAX_REPEAT)))
        {
            return;
        }
        if matches!(final_byte, b'S' | b'T' | b'L' | b'M')
            && !self.body.contains(&b';')
            && repeat.is_some_and(|count| count > MAX_SCROLL_LINES)
        {
            current.extend_from_slice(b"\x1b[");
            current.extend_from_slice(MAX_SCROLL_LINES.to_string().as_bytes());
            current.push(final_byte);
            return;
        }
        if matches!(final_byte, b'h' | b'l') && self.body.first() == Some(&b'?') {
            let parameters: Vec<_> = self.body[1..].split(|byte| *byte == b';').collect();
            if parameters.iter().any(|value| decimal(value) == Some(SYNC_UPDATE_MODE)) {
                let other: Vec<_> = parameters
                    .into_iter()
                    .filter(|value| decimal(value) != Some(SYNC_UPDATE_MODE))
                    .collect();
                if !other.is_empty() {
                    current.extend_from_slice(b"\x1b[?");
                    current.extend_from_slice(&other.join(&b';'));
                    current.push(final_byte);
                }
                Self::flush(pieces, current);
                pieces.push(if final_byte == b'h' {
                    FilteredPiece::SyncBegin
                } else {
                    FilteredPiece::SyncEnd
                });
                return;
            }
        }
        current.extend_from_slice(b"\x1b[");
        current.extend_from_slice(&self.body);
        current.push(final_byte);
    }

    fn osc_byte(&mut self, byte: u8, current: &mut Vec<u8>) {
        match byte {
            BEL | CAN | SUB => {
                self.finish_osc(current);
                self.state = State::Ground;
            }
            0x00..=0x1f => {}
            _ => self.collect(byte),
        }
    }

    fn finish_osc(&self, current: &mut Vec<u8>) {
        let code = self.body.split(|byte| *byte == b';').next().and_then(decimal);
        if !self.overflowed && code.is_some_and(|code| ALLOWED_OSC_CODES.contains(&code)) {
            current.extend_from_slice(b"\x1b]");
            current.extend_from_slice(&self.body);
            current.push(BEL);
        }
    }
}

fn decimal(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(
        bytes.iter().fold(0_u32, |value, byte| {
            value.saturating_mul(10).saturating_add(u32::from(byte - b'0'))
        }),
    )
}
