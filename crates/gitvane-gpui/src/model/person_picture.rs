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
