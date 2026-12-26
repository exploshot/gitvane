use providers::feedback::redact_for_remote;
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
pub struct PreviewPlaces(Option<(String, String)>);

impl PreviewPlaces {
    pub fn load(&mut self, identity: &PreviewIdentity, stored: Option<String>) {
        if self.place(identity).is_none() {
            if let Some(route) = stored {
                self.remember(identity, &route);
            }
        }
    }

    pub fn remember(&mut self, identity: &PreviewIdentity, route: &str) -> bool {
        let changed = shared_route(route) && self.place(identity) != Some(route);
        if changed {
            self.0 = Some((identity.pull_request_id.clone(), route.to_owned()));
        }
        changed
            && route
                .split('/')
                .all(|segment| redact_for_remote(segment).is_ok_and(|kept| kept == segment))
    }

    pub fn place(&self, identity: &PreviewIdentity) -> Option<&str> {
        let (pull_request, route) = self.0.as_ref()?;
        (*pull_request == identity.pull_request_id).then_some(route)
    }
}
