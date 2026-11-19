use shared_types::remote_connect::RemoteLossTail;

pub const TAIL_TEXT_BYTES: usize = 16 * 1024;
const REPLACEMENT: char = '\u{fffd}';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshStderrTail {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

impl SshStderrTail {
    pub fn retain(&mut self, chunk: &[u8], limit: usize) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > limit {
            let excess = self.bytes.len() - limit;
            self.bytes.drain(..excess);
            self.truncated = true;
        }
    }
}

pub fn loss_tail(tail: &SshStderrTail) -> Option<RemoteLossTail> {
    if tail.bytes.is_empty() {
        return None;
    }
    let sanitized: String = String::from_utf8_lossy(&tail.bytes)
        .chars()
        .map(|character| {
            if (character.is_control() && character != '\n' && character != '\t')
                || is_bidi_control(character)
            {
                REPLACEMENT
            } else {
                character
            }
        })
        .collect();
    let mut start = sanitized.len().saturating_sub(TAIL_TEXT_BYTES);
    while !sanitized.is_char_boundary(start) {
        start += 1;
    }
    Some(RemoteLossTail {
        truncated: tail.truncated || start > 0,
        text: sanitized[start..].to_owned(),
    })
}

fn is_bidi_control(character: char) -> bool {
    matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
