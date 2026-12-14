use std::collections::{HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitvane_core::{provider_adapter::Adapter, provider_service::ProviderService};
use gpui::{
    AnyImageCache, App, AppContext, Asset, Entity, FocusHandle, Global, Image, ImageCache,
    ImageCacheError, ImageCacheProvider, ImageFormat, ImageSource, ImgResourceLoader, IntoElement,
    KeyDownEvent, ObjectFit, ParentElement, RenderImage, Resource, SharedString, Styled, Window,
    anchored, deferred, div, image_cache, img, prelude::*, rgb,
};
use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
use providers::github_blob::BlobImage;
use shared_errors::Error;
use tokio::runtime::Handle;

use crate::{
    atoms::markdown_text,
    copy,
    element_ids::{DESCRIPTION_IMAGE_PREVIEW_ID, KEY_ESCAPE},
    organisms::FocusTrap,
    runtime::run_read_on,
    theme,
};

const MAX_DESCRIPTION_IMAGES: usize = 12;
const MAX_CACHED_IMAGES: usize = 24;
const CACHE_TTL: Duration = Duration::from_secs(300);

struct ImageRuntime {
    providers: Arc<ProviderService>,
    handle: Handle,
}

impl Global for ImageRuntime {}

pub fn install(providers: Arc<ProviderService>, handle: Handle, cx: &mut App) {
    cx.set_global(ImageRuntime { providers, handle });
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DescriptionImages {
    connection: String,
    remote_id: String,
    full_path: String,
    head: Option<(String, String)>,
}

impl DescriptionImages {
    pub(crate) fn new(
        connection: &str,
        remote_id: &str,
        full_path: &str,
        head: Option<(&str, &str)>,
    ) -> Self {
        Self {
            connection: connection.to_owned(),
            remote_id: remote_id.to_owned(),
            full_path: full_path.to_owned(),
            head: head.map(|(branch, oid)| (branch.to_owned(), oid.to_owned())),
        }
    }

    pub(crate) fn wrap(self, id: &'static str, text: impl Into<SharedString>) -> impl IntoElement {
        Description { scope: self, id, text: text.into() }
    }

    fn blob(&self, resource: &Resource) -> Option<BlobImage> {
        let Resource::Uri(uri) = resource else { return None };
        BlobImage::parse(uri, self.head.as_ref().map(|(branch, _)| branch.as_str()))
    }

    fn cached(
        &self,
        source: ImageSource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<ImageSource> {
        let ImageSource::Resource(resource) = source else { return Some(source) };
        let loaded = if let Some(image) = self.blob(&resource) {
            let request = Request { scope: self.clone(), image };
            if !cx.has_asset::<Request>(&request) {
                return None;
            }
            window.get_asset::<Request>(&request, cx)
        } else {
            if !cx.has_asset::<ImgResourceLoader>(&resource) {
                return None;
            }
            window.get_asset::<ImgResourceLoader>(&resource, cx)
        };
        loaded?.ok().map(ImageSource::Render)
    }
}

#[derive(IntoElement)]
struct Description {
    scope: DescriptionImages,
    id: &'static str,
    text: SharedString,
}

struct Preview {
    source: ImageSource,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

fn dismiss(state: &Entity<Option<Preview>>, window: &mut Window, cx: &mut App) {
    state.update(cx, |preview, cx| {
        if let Some(previous) = preview.take().and_then(|item| item.previous) {
            window.focus(&previous, cx);
        }
        cx.notify();
    });
}

impl RenderOnce for Description {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut hash = DefaultHasher::new();
        (&self.scope, &self.text).hash(&mut hash);
        let state = window.use_keyed_state((self.id, hash.finish()), cx, |_, _| None::<Preview>);
        let open = state.clone();
        let scope = self.scope.clone();
        let text = markdown_text(self.id, self.text).on_image_click(move |source, window, cx| {
            let Some(source) = scope.cached(source, window, cx) else { return };
            open.update(cx, |preview, cx| {
                let focus = cx.focus_handle();
                let previous = window.focused(cx);
                window.focus(&focus, cx);
                *preview = Some(Preview { source, focus, previous });
                cx.notify();
            });
        });
        let body = image_cache(self.scope).w_full().child(text);
        let Some(preview) = state.read(cx) else { return body };
        let keyboard = state.clone();
        let viewport = window.viewport_size();
        let overlay = div()
            .id(DESCRIPTION_IMAGE_PREVIEW_ID)
            .w(viewport.width)
            .h(viewport.height)
            .bg(rgb(theme::palette().surface))
            .occlude()
            .trap_focus(&preview.focus)
            .cursor_pointer()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                if event.keystroke.key == KEY_ESCAPE {
                    dismiss(&keyboard, window, cx);
                }
            })
            .child(img(preview.source.clone()).size_full().object_fit(ObjectFit::Contain))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                dismiss(&state, window, cx);
            });
        body.child(
            deferred(anchored().position(Default::default()).snap_to_window().child(overlay))
                .with_priority(theme::IMAGE_PREVIEW_PRIORITY),
        )
    }
}

impl ImageCacheProvider for DescriptionImages {
    fn provide(&mut self, _: &mut Window, cx: &mut App) -> AnyImageCache {
        cx.new(|_| Document { scope: self.clone(), images: HashSet::new() }).into()
    }
}

struct Document {
    scope: DescriptionImages,
    images: HashSet<BlobImage>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Request {
    scope: DescriptionImages,
    image: BlobImage,
}

#[derive(Default)]
struct Recent(VecDeque<(Request, Instant)>);

impl Global for Recent {}

impl Recent {
    fn touch(&mut self, request: &Request) -> Option<Request> {
        let now = Instant::now();
        if let Some(position) = self.0.iter().position(|(key, _)| key == request) {
            let (key, loaded) = self.0.remove(position)?;
            if loaded.elapsed() < CACHE_TTL {
                self.0.push_back((key, loaded));
                return None;
            }
            self.0.push_back((request.clone(), now));
            return Some(key);
        }
        self.0.push_back((request.clone(), now));
        if self.0.len() > MAX_CACHED_IMAGES {
            return self.0.pop_front().map(|(key, _)| key);
        }
        None
    }
}

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

fn unavailable() -> ImageCacheError {
    ImageCacheError::Asset(copy::IMAGE_LOAD_FAILED.into())
}

impl ImageCache for Document {
    fn load(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Loaded> {
        let Some(image) = self.scope.blob(resource) else {
            return window.use_asset::<ImgResourceLoader>(resource, cx);
        };
        if !self.images.contains(&image) && self.images.len() >= MAX_DESCRIPTION_IMAGES {
            return Some(Err(unavailable()));
        }
        self.images.insert(image.clone());
        let request = Request { scope: self.scope.clone(), image };
        if let Some(evicted) = cx.default_global::<Recent>().touch(&request) {
            if let Some(Ok(rendered)) = window.get_asset::<Request>(&evicted, cx) {
                cx.drop_image(rendered, Some(window));
            }
            cx.remove_asset::<Request>(&evicted);
        }
        window.use_asset::<Request>(&request, cx)
    }
}

impl Asset for Request {
    type Source = Self;
    type Output = Loaded;

    fn load(request: Request, cx: &mut App) -> impl Future<Output = Loaded> + Send + 'static {
        let renderer = cx.svg_renderer();
        let runtime = cx
            .try_global::<ImageRuntime>()
            .map(|runtime| (Arc::clone(&runtime.providers), runtime.handle.clone()));
        async move {
            let (providers, handle) = runtime.ok_or_else(unavailable)?;
            let bytes = run_read_on(&handle, async move {
                let scope = request.scope;
                let connection = providers.connection(&scope.connection).await?;
                let Adapter::GitHub(github) = &connection.adapter else {
                    return Err(Error::Validation { reason: copy::IMAGE_UNSUPPORTED.to_owned() });
                };
                let repo = RepositoryIdentity::new(
                    github.scope().clone(),
                    RemoteRepositoryId::new(&scope.remote_id)?,
                    RepositoryLocator::parse(&scope.full_path)?,
                );
                github.description_image(&repo, &request.image).await
            })
            .await
            .map_err(|_| unavailable())?;
            Image::from_bytes(ImageFormat::Png, bytes).to_image_data(renderer).map_err(Into::into)
        }
    }
}
