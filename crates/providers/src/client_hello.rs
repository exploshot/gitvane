const HANDSHAKE_RECORD: u8 = 22;
const CLIENT_HELLO: usize = 1;
const VERSION_BYTES: usize = 2;
const RANDOM_BYTES: usize = 32;
const SERVER_NAME_EXTENSION: usize = 0;
const HOST_NAME_KIND: usize = 0;
const MAX_HELLO_BYTES: usize = 16 * 1024;

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, bytes: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(bytes)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self, bytes: usize) -> Option<usize> {
        Some(self.take(bytes)?.iter().fold(0, |total, byte| (total << 8) | usize::from(*byte)))
    }

    fn sized(&mut self, length_bytes: usize) -> Option<Self> {
        let length = self.number(length_bytes)?;
        self.take(length).map(Fields)
    }

    fn end(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

fn server_name(mut hello: Fields<'_>) -> Option<&str> {
    hello.take(VERSION_BYTES + RANDOM_BYTES)?;
    hello.sized(1)?;
    hello.sized(2)?;
    hello.sized(1)?;
    let mut extensions = hello.sized(2)?;
    hello.end()?;
    let mut found = None;
    while extensions.end().is_none() {
        let kind = extensions.number(2)?;
        let mut extension = extensions.sized(2)?;
        if kind != SERVER_NAME_EXTENSION {
            continue;
        }
        let mut names = extension.sized(2)?;
        extension.end()?;
        if names.number(1)? != HOST_NAME_KIND || found.is_some() {
            return None;
        }
        found = Some(std::str::from_utf8(names.sized(2)?.0).ok()?);
        names.end()?;
    }
    found
}

pub(crate) fn hello_names(received: &[u8], host: &str) -> Option<bool> {
    let mut records = Fields(received);
    let mut handshake = Vec::new();
    loop {
        if records.0.first().is_some_and(|kind| *kind != HANDSHAKE_RECORD) {
            return Some(false);
        }
        let record = records.take(1 + VERSION_BYTES).and_then(|_| records.sized(2));
        let Some(Fields(record)) = record else {
            return (received.len() > MAX_HELLO_BYTES).then_some(false);
        };
        handshake.extend_from_slice(record);
        let mut message = Fields(&handshake);
        if message.number(1) != Some(CLIENT_HELLO) {
            return Some(false);
        }
        if let Some(hello) = message.sized(3) {
            return Some(server_name(hello).is_some_and(|name| name.eq_ignore_ascii_case(host)));
        }
    }
}
