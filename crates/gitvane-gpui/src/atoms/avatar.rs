use gpui::prelude::*;
use gpui::{
    App, Div, IntoElement, ObjectFit, SharedString, StyleRefinement, Window, div, img,
    linear_color_stop, linear_gradient, px, rgb,
};

use providers::avatar::AvatarOrigin;

use crate::avatar_images;
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AvatarSource {
    pub url: String,
    pub origin: AvatarOrigin,
}

#[derive(IntoElement)]
pub struct Avatar {
    base: Div,
    initials: SharedString,
    source: Option<AvatarSource>,
    login: Option<SharedString>,
}

impl Avatar {
    pub fn image(mut self, source: Option<AvatarSource>) -> Self {
        self.source = source;
        self
    }

    pub fn login(mut self, login: impl Into<SharedString>) -> Self {
        self.login = Some(login.into());
        self
    }
}

impl Styled for Avatar {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = avatar_images::picture_source(self.login.as_deref(), self.source.as_ref(), cx);
        let loaded = source.as_ref().and_then(|source| avatar_images::resolve(source, cx));
        match loaded {
            Some(image) => {
                let initials = self.initials;
                self.base.child(
                    img(image)
                        .size_full()
                        .rounded_full()
                        .object_fit(ObjectFit::Cover)
                        .with_fallback(move || div().child(initials.clone()).into_any_element()),
                )
            }
            None => self.base.child(self.initials),
        }
    }
}

pub fn avatar(initials: impl Into<SharedString>, size_px: f32) -> Avatar {
    let palette = theme::palette();
    let base = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded_full()
        .bg(linear_gradient(
            theme::AVATAR_GRADIENT_ANGLE_DEG,
            linear_color_stop(rgb(palette.accent), 0.0),
            linear_color_stop(rgb(palette.blue), 1.0),
        ))
        .text_size(px(theme::AVATAR_TEXT_PX))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(palette.on_accent));
    Avatar { base, initials: initials.into(), source: None, login: None }
}
