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
