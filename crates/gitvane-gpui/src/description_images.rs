use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitvane_core::{provider_adapter::Adapter, provider_service::ProviderService};
use gpui::{
    AnyImageCache, App, AppContext, Asset, Global, Image, ImageCache, ImageCacheError,
    ImageCacheProvider, ImageFormat, ImgResourceLoader, IntoElement, ParentElement, RenderImage,
    Resource, Styled, Window, image_cache,
};
use providers::contract::identity::{RemoteRepositoryId, RepositoryIdentity, RepositoryLocator};
use providers::github_blob::BlobImage;
use shared_errors::Error;
use tokio::runtime::Handle;

use crate::{copy, runtime::run_read_on};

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

    pub(crate) fn wrap(self, text: impl IntoElement) -> impl IntoElement {
        image_cache(self).w_full().child(text)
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
        let branch = self.scope.head.as_ref().map(|(name, _)| name.as_str());
        let Resource::Uri(uri) = resource else {
            return window.use_asset::<ImgResourceLoader>(resource, cx);
        };
        let Some(image) = BlobImage::parse(uri, branch) else {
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
