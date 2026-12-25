use std::collections::HashMap;

use gpui::Global;
use shared_types::preview::PreviewIdentity;
use workspace_runtime::preview_routes::shared_route;

use crate::{copy, theme};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewViewport {
    #[default]
    Panel,
    Tablet,
    Phone,
}

impl PreviewViewport {
    pub const ALL: [Self; 3] = [Self::Panel, Self::Tablet, Self::Phone];

    pub fn label(self) -> &'static str {
        match self {
            Self::Panel => copy::PREVIEW_VIEWPORT_PANEL,
            Self::Tablet => copy::PREVIEW_VIEWPORT_TABLET,
            Self::Phone => copy::PREVIEW_VIEWPORT_PHONE,
        }
    }

    pub fn width(self) -> Option<f32> {
        match self {
            Self::Panel => None,
            Self::Tablet => Some(theme::PREVIEW_TABLET_WIDTH_PX),
            Self::Phone => Some(theme::PREVIEW_PHONE_WIDTH_PX),
        }
    }
}

#[derive(Debug, Default)]
pub struct PreviewPlaces(HashMap<(String, String), String>);

impl Global for PreviewPlaces {}

fn pull_request(identity: &PreviewIdentity) -> (String, String) {
    (identity.repository_identity.clone(), identity.pull_request_id.clone())
}

impl PreviewPlaces {
    pub fn remember(&mut self, identity: &PreviewIdentity, route: &str) {
        if shared_route(route) {
            self.0.insert(pull_request(identity), route.to_owned());
        }
    }

    pub fn place(&self, identity: &PreviewIdentity) -> Option<&str> {
        self.0.get(&pull_request(identity)).map(String::as_str)
    }
}
