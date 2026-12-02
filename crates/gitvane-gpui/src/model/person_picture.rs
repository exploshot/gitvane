use providers::avatar::AvatarOrigin;
use shared_types::provider::ProviderKind;

use crate::atoms::AvatarSource;

const GITHUB_HOST: &str = "github.com";
const GITHUB_NOREPLY_DOMAIN: &str = "users.noreply.github.com";
const GITHUB_WEB_URL: &str = "https://github.com";
const GITHUB_AVATAR_USER_URL: &str = "https://avatars.githubusercontent.com/u/";
const GITHUB_AVATAR_LOGIN_URL: &str = "https://avatars.githubusercontent.com/";
const NOREPLY_ID_SEPARATOR: char = '+';

pub fn noreply_picture(email: &str) -> Option<AvatarSource> {
    let (local, domain) = email.rsplit_once('@')?;
    if !domain.eq_ignore_ascii_case(GITHUB_NOREPLY_DOMAIN) {
        return None;
    }
    let (id, _login) = local.split_once(NOREPLY_ID_SEPARATOR)?;
    let numeric = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    numeric.then(|| AvatarSource {
        url: format!("{GITHUB_AVATAR_USER_URL}{id}"),
        origin: AvatarOrigin::for_connection(ProviderKind::GitHub, GITHUB_WEB_URL),
    })
}

pub fn login_picture(origin: &AvatarOrigin, login: &str) -> Option<AvatarSource> {
    match origin {
        AvatarOrigin::Permitted(hosts) if hosts.connection_host() == GITHUB_HOST => {
            Some(AvatarSource {
                url: format!("{GITHUB_AVATAR_LOGIN_URL}{login}"),
                origin: origin.clone(),
            })
        }
        AvatarOrigin::Permitted(_) | AvatarOrigin::Unavailable(_) => None,
    }
}
