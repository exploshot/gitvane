use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, percent_decode, percent_encode};
use zeroize::Zeroizing;

use crate::git_config_credentials::{
    EXPIRY_KEY, HOST_KEY, PASSWORD_KEY, PATH_KEY, PROTOCOL_KEY, REFRESH_TOKEN_KEY, USERNAME_KEY,
    attribute_lines,
};

pub(super) type Secret = Zeroizing<Vec<u8>>;

const SCHEME_SEPARATOR: &[u8] = b"://";
const LINE_MARKS_LENGTH: usize = b"://:@/\n".len();
const ENCODED_BYTE_LENGTH: usize = b"%00".len();
const AUTHORITY_ENDS: [u8; 3] = *b"/?#";
const UNDECODABLE: [u8; 2] = *b"\n\0";
const RESERVED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
const RESERVED_IN_PATH: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

pub(super) struct Credential {
    protocol: Secret,
    host: Secret,
    path: Option<Secret>,
    username: Option<Secret>,
    password: Option<Secret>,
    expiry: Option<Secret>,
    refresh_token: Option<Secret>,
}

impl Credential {
    pub(super) fn parse(input: &[u8]) -> Option<Self> {
        let value = |key: &str| {
            input
                .split(|byte| *byte == b'\n')
                .find_map(|line| line.strip_prefix(key.as_bytes())?.strip_prefix(b"="))
                .map(|value| Zeroizing::new(value.to_vec()))
        };
        Some(Self {
            protocol: value(PROTOCOL_KEY)?,
            host: value(HOST_KEY)?,
            path: value(PATH_KEY),
            username: value(USERNAME_KEY),
            password: value(PASSWORD_KEY),
            expiry: value(EXPIRY_KEY),
            refresh_token: value(REFRESH_TOKEN_KEY),
        })
    }

    pub(super) fn from_line(line: &[u8]) -> Option<Self> {
        let scheme_end = line
            .windows(SCHEME_SEPARATOR.len())
            .position(|separator| separator == SCHEME_SEPARATOR)?;
        let rest = &line[scheme_end + SCHEME_SEPARATOR.len()..];
        let (authority, path) = match rest.iter().position(|byte| AUTHORITY_ENDS.contains(byte)) {
            Some(end) => rest.split_at(end),
            None => rest.split_at(rest.len()),
        };
        let at = authority.iter().position(|byte| *byte == b'@')?;
        let colon = authority[..at].iter().position(|byte| *byte == b':')?;
        let inner = |byte: &u8| *byte != b'/';
        let path = match (path.iter().position(inner), path.iter().rposition(inner)) {
            (Some(first), Some(last)) => Some(decoded(&path[first..=last])?),
            _ => None,
        };
        Some(Self {
            protocol: Zeroizing::new(line[..scheme_end].to_vec()),
            host: decoded(&authority[at + 1..])?,
            path,
            username: Some(decoded(&authority[..colon])?),
            password: Some(decoded(&authority[colon + 1..at])?),
            expiry: None,
            refresh_token: None,
        })
    }

    pub(super) fn to_line(&self) -> Option<Secret> {
        let (username, password) = (self.username.as_ref()?, self.password.as_ref()?);
        let path_length = self.path.as_ref().map_or(0, |path| path.len());
        let encoded = username.len() + password.len() + self.host.len() + path_length;
        let capacity = self.protocol.len() + LINE_MARKS_LENGTH + encoded * ENCODED_BYTE_LENGTH;
        let mut line = Zeroizing::new(Vec::with_capacity(capacity));
        line.extend_from_slice(&self.protocol);
        line.extend_from_slice(SCHEME_SEPARATOR);
        encode(&mut line, username, RESERVED);
        line.push(b':');
        encode(&mut line, password, RESERVED);
        line.push(b'@');
        encode(&mut line, &self.host, RESERVED);
        if let Some(path) = &self.path {
            line.push(b'/');
            encode(&mut line, path, RESERVED_IN_PATH);
        }
        line.push(b'\n');
        Some(line)
    }

    pub(super) fn is_complete(&self) -> bool {
        self.username.is_some() && self.password.is_some()
    }

    pub(super) fn serves(&self, wanted: &Self) -> bool {
        self.protocol == wanted.protocol
            && self.host == wanted.host
            && admits(&wanted.path, &self.path)
            && admits(&wanted.username, &self.username)
    }

    pub(super) fn is_refused_by(&self, refused: &Self) -> bool {
        self.serves(refused) && admits(&refused.password, &self.password)
    }

    pub(super) fn answer(&self) -> Vec<u8> {
        attribute_lines(&[
            (USERNAME_KEY, bytes(&self.username)),
            (PASSWORD_KEY, bytes(&self.password)),
            (EXPIRY_KEY, bytes(&self.expiry)),
            (REFRESH_TOKEN_KEY, bytes(&self.refresh_token)),
        ])
    }
}

fn admits(wanted: &Option<Secret>, held: &Option<Secret>) -> bool {
    wanted.is_none() || wanted == held
}

fn bytes(value: &Option<Secret>) -> Option<&[u8]> {
    value.as_ref().map(|value| value.as_slice())
}

fn encode(line: &mut Vec<u8>, value: &[u8], reserved: &'static AsciiSet) {
    for part in percent_encode(value, reserved) {
        line.extend_from_slice(part.as_bytes());
    }
}

fn decoded(value: &[u8]) -> Option<Secret> {
    let mut plain: Secret = Zeroizing::new(Vec::with_capacity(value.len()));
    plain.extend(percent_decode(value));
    let readable = !plain.iter().any(|byte| UNDECODABLE.contains(byte));
    readable.then_some(plain)
}
