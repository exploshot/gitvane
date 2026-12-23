use shared_types::agent_tooling::TOOL_TEXT_REDACTION;

#[derive(Clone, Default)]
pub(crate) struct RunValueRedactor {
    value: Vec<u8>,
    held: Vec<u8>,
}

impl RunValueRedactor {
    pub(crate) fn new(value: &str) -> Self {
        Self { value: value.as_bytes().to_vec(), held: Vec::new() }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.value.is_empty() {
            return bytes.to_vec();
        }
        self.held.extend_from_slice(bytes);
        let mut rest = self.held.as_slice();
        let mut clean = Vec::with_capacity(rest.len());
        while let Some(at) =
            rest.windows(self.value.len()).position(|window| window == self.value.as_slice())
        {
            clean.extend_from_slice(&rest[..at]);
            clean.extend_from_slice(TOOL_TEXT_REDACTION.as_bytes());
            rest = &rest[at + self.value.len()..];
        }
        let mut split = rest.len().saturating_sub(self.value.len() - 1);
        while !self.value.starts_with(&rest[split..]) {
            split += 1;
        }
        clean.extend_from_slice(&rest[..split]);
        self.held = rest[split..].to_vec();
        clean
    }

    pub(crate) fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }
}
