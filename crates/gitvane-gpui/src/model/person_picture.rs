use std::collections::HashMap;

use providers::avatar::{AvatarOrigin, PictureLookup};

use crate::atoms::AvatarSource;

fn source(origin: &AvatarOrigin, lookup: PictureLookup) -> Option<AvatarSource> {
    match lookup {
        PictureLookup::Url(url) => Some(AvatarSource { url, origin: origin.clone() }),
        PictureLookup::NotGithub | PictureLookup::NotNoreply | PictureLookup::InvalidLogin => None,
    }
}

pub fn login_picture(origin: &AvatarOrigin, login: &str) -> Option<AvatarSource> {
    source(origin, origin.github_login_picture(login))
}

pub fn noreply_picture(origin: &AvatarOrigin, email: &str) -> Option<AvatarSource> {
    source(origin, origin.github_noreply_picture(email))
}

pub fn email_picture(
    origin: &AvatarOrigin,
    logins: &HashMap<String, String>,
    email: &str,
) -> Option<AvatarSource> {
    noreply_picture(origin, email).or_else(|| {
        logins.get(&email.to_ascii_lowercase()).and_then(|login| login_picture(origin, login))
    })
}
