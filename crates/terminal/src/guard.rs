use unicode_width::UnicodeWidthChar;

use crate::limits::{MAX_OSC_BYTES, MAX_REPEAT};

const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1A;
const ESC: u8 = 0x1B;
const OSC_OPEN: u8 = b']';
const CSI_OPEN: u8 = b'[';
const PRIVATE_MARKER: u8 = b'?';
const PARAM_SEPARATOR: u8 = b';';
const REP_FINAL: u8 = b'b';
const SET_MODE_FINAL: u8 = b'h';
const RESET_MODE_FINAL: u8 = b'l';
const SYNC_UPDATE_MODE: u32 = 2026;

const ALLOWED_OSC_CODES: [u32; 8] = [4, 10, 11, 12, 104, 110, 111, 112];

fn is_escape_stay_byte(byte: u8) -> bool {
    matches!(byte, 0x00..=0x17 | 0x19 | 0x1B..=0x1F | 0x7F..=0xFF)
}

fn is_csi_final_byte(byte: u8) -> bool {
    (0x40..=0x7E).contains(&byte)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Csi,
    Osc,
    OscStringTerminator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilteredPiece {
    Bytes(Vec<u8>),
    CombiningMark(char),
    SyncBegin,
    SyncEnd,
}

#[derive(Default)]
struct CsiScan {
    value: Option<u32>,
    private: bool,
    first_byte: bool,
}

pub(crate) struct Guard {
    state: State,
    csi: CsiScan,
    osc_body: Vec<u8>,
    osc_overflowed: bool,
    pending_utf8: Vec<u8>,
    last_was_mark: bool,
}

impl Guard {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Ground,
            csi: CsiScan::default(),
            osc_body: Vec::new(),
            osc_overflowed: false,
            pending_utf8: Vec::new(),
            last_was_mark: false,
        }
    }

    pub(crate) fn filter(&mut self, input: &[u8]) -> Vec<FilteredPiece> {
        let mut pieces = Vec::new();
        let mut current = Vec::new();
        for &byte in input {
            match self.state {
                State::Ground => self.ground_byte(byte, &mut pieces, &mut current),
                State::Escape => self.escape_byte(byte, &mut current),
                State::Csi => self.csi_byte(byte, &mut pieces, &mut current),
                State::Osc => self.osc_byte(byte, &mut current),
                State::OscStringTerminator => self.osc_escape_byte(byte, &mut current),
            }
        }
        if !current.is_empty() {
            pieces.push(FilteredPiece::Bytes(current));
        }
        pieces
    }

    fn ground_byte(&mut self, byte: u8, pieces: &mut Vec<FilteredPiece>, current: &mut Vec<u8>) {
        if byte == ESC {
            if !self.pending_utf8.is_empty() {
                current.append(&mut self.pending_utf8);
            }
            self.state = State::Escape;
            return;
        }
        if !self.pending_utf8.is_empty() || byte >= 0x80 {
            self.decode_utf8_byte(byte, pieces, current);
            return;
        }
        self.last_was_mark = false;
        current.push(byte);
    }

    fn decode_utf8_byte(
        &mut self,
        byte: u8,
        pieces: &mut Vec<FilteredPiece>,
        current: &mut Vec<u8>,
    ) {
        self.pending_utf8.push(byte);
        let expected = match self.pending_utf8[0] {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        if self.pending_utf8.len() < expected {
            return;
        }
        let decoded =
            std::str::from_utf8(&self.pending_utf8).ok().and_then(|text| text.chars().next());
        match decoded {
            Some('\u{80}'..='\u{9F}') => {}
            Some(character) if UnicodeWidthChar::width(character) == Some(0) => {
                if !current.is_empty() {
                    pieces.push(FilteredPiece::Bytes(std::mem::take(current)));
                }
                pieces.push(FilteredPiece::CombiningMark(character));
                self.last_was_mark = true;
            }
            Some(_) => {
                current.append(&mut self.pending_utf8);
                self.last_was_mark = false;
            }
            None => {
                current.append(&mut self.pending_utf8);
            }
        }
        self.pending_utf8.clear();
    }

    fn escape_byte(&mut self, byte: u8, current: &mut Vec<u8>) {
        match byte {
            CAN | SUB => {
                self.state = State::Ground;
            }
            OSC_OPEN => {
                self.osc_body.clear();
                self.osc_overflowed = false;
                self.state = State::Osc;
            }
            CSI_OPEN => {
                self.csi = CsiScan { value: None, private: false, first_byte: true };
                current.push(ESC);
                current.push(CSI_OPEN);
                self.state = State::Csi;
            }
            _ if is_escape_stay_byte(byte) => {}
            _ => {
                current.push(ESC);
                current.push(byte);
                self.state = State::Ground;
            }
        }
    }

    fn csi_byte(&mut self, byte: u8, pieces: &mut Vec<FilteredPiece>, current: &mut Vec<u8>) {
        if byte == ESC {
            self.state = State::Escape;
            return;
        }
        if self.csi.first_byte {
            self.csi.private = byte == PRIVATE_MARKER;
            self.csi.first_byte = false;
        }
        if byte.is_ascii_digit() {
            let digit = u32::from(byte - b'0');
            self.csi.value = Some(match self.csi.value {
                Some(value) => value.saturating_mul(10).saturating_add(digit),
                None => digit,
            });
        } else if byte == PARAM_SEPARATOR {
            self.csi.value = None;
        }
        if is_csi_final_byte(byte) {
            self.finish_csi(byte, pieces, current);
            self.state = State::Ground;
            return;
        }
        current.push(byte);
    }

    fn finish_csi(
        &mut self,
        final_byte: u8,
        pieces: &mut Vec<FilteredPiece>,
        current: &mut Vec<u8>,
    ) {
        let count = match self.csi.value {
            Some(value) => value,
            None => 1,
        };
        if final_byte == REP_FINAL
            && !self.csi.private
            && (count > u32::from(MAX_REPEAT) || self.last_was_mark)
        {
            current.push(CAN);
            return;
        }
        current.push(final_byte);
        if self.csi.private && self.csi.value == Some(SYNC_UPDATE_MODE) {
            if final_byte == SET_MODE_FINAL {
                pieces.push(FilteredPiece::SyncBegin);
            } else if final_byte == RESET_MODE_FINAL {
                pieces.push(FilteredPiece::SyncEnd);
            }
        }
    }

    fn osc_byte(&mut self, byte: u8, current: &mut Vec<u8>) {
        match byte {
            BEL => {
                self.finish_osc(current);
                self.state = State::Ground;
            }
            CAN | SUB => {
                self.state = State::Ground;
            }
            ESC => {
                self.finish_osc(current);
                self.state = State::OscStringTerminator;
            }
            _ => {
                if self.osc_body.len() < MAX_OSC_BYTES {
                    self.osc_body.push(byte);
                } else {
                    self.osc_overflowed = true;
                }
            }
        }
    }

    fn osc_escape_byte(&mut self, byte: u8, current: &mut Vec<u8>) {
        if byte == b'\\' {
            self.state = State::Ground;
            return;
        }
        self.state = State::Escape;
        self.escape_byte(byte, current);
    }

    fn finish_osc(&mut self, current: &mut Vec<u8>) {
        if self.osc_overflowed {
            return;
        }
        let Some(code) = osc_code(&self.osc_body) else {
            return;
        };
        if !ALLOWED_OSC_CODES.contains(&code) {
            return;
        }
        current.push(ESC);
        current.push(OSC_OPEN);
        current.extend_from_slice(&self.osc_body);
        current.push(BEL);
    }
}

fn osc_code(body: &[u8]) -> Option<u32> {
    let mut value: Option<u32> = None;
    for &byte in body {
        if byte < 0x20 {
            continue;
        }
        if byte == PARAM_SEPARATOR {
            break;
        }
        if !byte.is_ascii_digit() {
            return None;
        }
        let digit = u32::from(byte - b'0');
        value = Some(match value {
            Some(current) => current.saturating_mul(10).saturating_add(digit),
            None => digit,
        });
    }
    value
}
