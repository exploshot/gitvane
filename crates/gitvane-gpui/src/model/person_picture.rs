use providers::avatar::AvatarOrigin;
use shared_types::provider::ProviderKind;

use crate::atoms::AvatarSource;

const GITHUB_NOREPLY_DOMAIN: &str = "users.noreply.github.com";
const GITHUB_WEB_URL: &str = "https://github.com";
const GITHUB_AVATAR_USER_URL: &str = "https://avatars.githubusercontent.com/u/";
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
