use providers::avatar::AvatarOrigin;
use reqwest::Url;

use crate::atoms::AvatarSource;

const GITHUB_HOST: &str = "github.com";
const GITHUB_AVATAR_BASE: &str = "https://avatars.githubusercontent.com";
const GITHUB_NOREPLY_DOMAIN: &str = "users.noreply.github.com";
const USER_ID_SEGMENT: &str = "u";
const NOREPLY_ID_SEPARATOR: char = '+';
const LOGIN_SEPARATOR: char = '-';
const LOGIN_MAX_CHARS: usize = 39;

pub fn is_github(origin: &AvatarOrigin) -> bool {
    match origin {
        AvatarOrigin::Permitted(hosts) => hosts.connection_host() == GITHUB_HOST,
        AvatarOrigin::Unavailable(_) => false,
    }
}

fn picture_at(origin: &AvatarOrigin, segments: &[&str]) -> Option<AvatarSource> {
    if !is_github(origin) {
        return None;
    }
    let Ok(mut url) = Url::parse(GITHUB_AVATAR_BASE) else {
        return None;
    };
    let Ok(mut path) = url.path_segments_mut() else {
        return None;
    };
    path.pop_if_empty().extend(segments);
    drop(path);
    Some(AvatarSource { url: url.into(), origin: origin.clone() })
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= LOGIN_MAX_CHARS
        && !login.starts_with(LOGIN_SEPARATOR)
        && !login.ends_with(LOGIN_SEPARATOR)
        && !login.contains("--")
        && login.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub fn login_picture(origin: &AvatarOrigin, login: &str) -> Option<AvatarSource> {
    valid_login(login).then(|| picture_at(origin, &[login])).flatten()
}

pub fn noreply_picture(origin: &AvatarOrigin, email: &str) -> Option<AvatarSource> {
    let (local, domain) = email.rsplit_once('@')?;
    if !domain.eq_ignore_ascii_case(GITHUB_NOREPLY_DOMAIN) {
        return None;
    }
    match local.split_once(NOREPLY_ID_SEPARATOR) {
        Some((id, _)) if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) => {
            picture_at(origin, &[USER_ID_SEGMENT, id])
        }
        Some(_) => None,
        None => login_picture(origin, local),
    }
}
