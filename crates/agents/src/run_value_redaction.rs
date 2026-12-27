use shared_types::agent_tooling::TOOL_TEXT_REDACTION;

#[derive(Clone, Default)]
pub(crate) struct RunValueRedactor {
    values: Vec<Vec<u8>>,
    held: Vec<u8>,
}

impl RunValueRedactor {
    pub(crate) fn of(values: impl IntoIterator<Item = Vec<u8>>) -> Self {
        let values = values.into_iter().filter(|value| !value.is_empty()).collect();
        Self { values, held: Vec::new() }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.values.is_empty() {
            return bytes.to_vec();
        }
        self.held.extend_from_slice(bytes);
        let (clean, held) = self.cleaned(false);
        self.held = held;
        clean
    }

    pub(crate) fn finish(&mut self) -> Vec<u8> {
        let (mut clean, held) = self.cleaned(true);
        clean.extend_from_slice(&held);
        self.held.clear();
        clean
    }

    fn cleaned(&self, ended: bool) -> (Vec<u8>, Vec<u8>) {
        let mut rest = self.held.as_slice();
        let mut clean = Vec::with_capacity(rest.len());
        loop {
            let pending = if ended { rest.len() } else { self.unfinished_from(rest) };
            let found = self
                .values
                .iter()
                .filter_map(|value| {
                    let at = rest.windows(value.len()).position(|window| window == value)?;
                    Some((at, std::cmp::Reverse(value.len())))
                })
                .min()
                .filter(|(at, _)| *at < pending);
            let Some((at, std::cmp::Reverse(length))) = found else {
                clean.extend_from_slice(&rest[..pending]);
                return (clean, rest[pending..].to_vec());
            };
            clean.extend_from_slice(&rest[..at]);
            clean.extend_from_slice(TOOL_TEXT_REDACTION.as_bytes());
            rest = &rest[at + length..];
        }
    }

    fn unfinished_from(&self, rest: &[u8]) -> usize {
        let unfinished = (0..rest.len()).find(|start| {
            let tail = &rest[*start..];
            self.values.iter().any(|value| value.len() > tail.len() && value.starts_with(tail))
        });
        match unfinished {
            Some(start) => start,
            None => rest.len(),
        }
    }
}
