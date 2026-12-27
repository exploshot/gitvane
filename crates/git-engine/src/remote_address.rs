use shared_errors::Error;

use crate::remote_guard::{is_scp_like_remote_url, url_without_userinfo};

const QUERY_SEPARATOR: char = '?';
const FRAGMENT_SEPARATOR: char = '#';
const UNSAFE_REMOTE_ADDRESS: &str =
    "a remote address cannot begin with '-' or hold control characters";
const REMOTE_ADDRESS_HOLDS_PASSWORD: &str =
    "the remote address holds a password; use a connected account, a user name alone is fine";

const SCHEME_SEPARATOR: &str = "://";
const SCP_SEPARATOR: char = ':';
const PATH_SEPARATOR: char = '/';
const LOGIN_SEPARATOR: char = '@';
const LOGIN_PUNCTUATION: [char; 3] = ['.', '_', '-'];
const OPTION_PREFIX: char = '-';
const SSH_URL_SCHEME: &str = "ssh";

pub fn remote_login(url: &str) -> Option<&str> {
    let authority = match url.split_once(SCHEME_SEPARATOR) {
        Some((_, remainder)) => remainder.split(PATH_SEPARATOR).next(),
        None if is_scp_like_remote_url(url) => url.split(SCP_SEPARATOR).next(),
        None => None,
    };
    authority?.rsplit_once(LOGIN_SEPARATOR).map(|(login, _)| login)
}

fn url_with_plain_ssh_login(url: &str) -> bool {
    let authority = match url.split_once(SCHEME_SEPARATOR) {
        Some((scheme, remainder)) if scheme.eq_ignore_ascii_case(SSH_URL_SCHEME) => {
            remainder.split(PATH_SEPARATOR).next()
        }
        Some(_) => None,
        None if is_scp_like_remote_url(url) => url.split(SCP_SEPARATOR).next(),
        None => None,
    };
    authority.and_then(|authority| authority.split_once(LOGIN_SEPARATOR)).is_some_and(
        |(login, host)| {
            !login.is_empty()
                && !login.starts_with(OPTION_PREFIX)
                && login.chars().all(|letter| {
                    letter.is_ascii_alphanumeric() || LOGIN_PUNCTUATION.contains(&letter)
                })
                && !host.starts_with(OPTION_PREFIX)
                && !host.contains(LOGIN_SEPARATOR)
        },
    )
}

pub(crate) fn url_carries_credentials(url: &str) -> bool {
    match url.split_once(SCHEME_SEPARATOR) {
        Some((scheme, remainder)) => remainder
            .split(PATH_SEPARATOR)
            .next()
            .and_then(|authority| authority.rsplit_once(LOGIN_SEPARATOR))
            .is_some_and(|(login, _)| {
                !scheme.eq_ignore_ascii_case(SSH_URL_SCHEME) || login.contains(SCP_SEPARATOR)
            }),
        None => scp_hides_password(url),
    }
}

pub(crate) fn scp_hides_password(url: &str) -> bool {
    is_scp_like_remote_url(url)
        && url
            .split_once(SCP_SEPARATOR)
            .and_then(|(_, path)| path.rsplit_once(LOGIN_SEPARATOR))
            .is_some_and(|(_, host)| host.contains(SCP_SEPARATOR))
}

pub(crate) fn displayed_url(url: &str) -> String {
    if url_with_plain_ssh_login(url) && !scp_hides_password(url) {
        url.to_owned()
    } else {
        url_without_userinfo(url)
    }
}

pub(crate) fn validated_remote_url(url: &str) -> Result<(), Error> {
    let refusal = if url.starts_with(OPTION_PREFIX) || url.chars().any(char::is_control) {
        UNSAFE_REMOTE_ADDRESS
    } else if holds_password(url) {
        REMOTE_ADDRESS_HOLDS_PASSWORD
    } else {
        return Ok(());
    };
    Err(Error::Validation { reason: refusal.to_owned() })
}

fn holds_password(url: &str) -> bool {
    let userinfo = match url.split_once(SCHEME_SEPARATOR) {
        Some((_, rest)) => rest
            .split([PATH_SEPARATOR, QUERY_SEPARATOR, FRAGMENT_SEPARATOR])
            .next()
            .and_then(|authority| authority.rsplit_once(LOGIN_SEPARATOR))
            .map(|(userinfo, _)| userinfo),
        None => url
            .split(PATH_SEPARATOR)
            .next()
            .and_then(|head| head.split_once(LOGIN_SEPARATOR))
            .filter(|(_, host)| host.contains(SCP_SEPARATOR))
            .map(|(userinfo, _)| userinfo),
    };
    userinfo.is_some_and(|userinfo| userinfo.contains(SCP_SEPARATOR))
}
