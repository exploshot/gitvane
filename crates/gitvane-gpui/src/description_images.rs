use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitvane_core::{
    description_images::{DescriptionImage, DescriptionImageScope},
    issue_intake::IssueIntake,
    provider_service::ProviderService,
};
use gpui::{
    AnyImageCache, App, AppContext, Asset, Entity, Global, Image, ImageCache, ImageCacheError,
    ImageCacheProvider, ImageFormat, ImageSource, ImgResourceLoader, IntoElement, ObjectFit,
    ParentElement, RenderImage, Resource, SharedString, Styled, Window, image_cache, img,
    prelude::*, px,
};
use gpui_base::v_flex;
use tokio::runtime::Handle;

use crate::{
    atoms::markdown_text,
    copy,
    lru::Lru,
    messages::{
        MessageCentre, MessageKey, MessageKind, MessageSeverity, failure_detail,
        install_diagram_reports,
    },
    model::{BodySegment, body_segments},
    molecules::{PICTURE_ACTIVE_WINDOW, PICTURE_BYTE_BUDGET, rendered_bytes, suggestion_block},
    organisms::{FullSizeView, diagram_block},
    runtime::run_read_on,
    theme,
};

const MAX_DESCRIPTION_IMAGES: usize = 12;
const VISIBLE_DESCRIPTIONS: usize = 2;
const MAX_CACHED_IMAGES: usize = MAX_DESCRIPTION_IMAGES * VISIBLE_DESCRIPTIONS;
const CACHE_TTL: Duration = Duration::from_secs(300);
const REPORTED_SCOPE_LIMIT: usize = 64;
const REPORTED_DETAIL_LIMIT: usize = 16;
const MESSAGE_GROUP: &str = "description-image:";

#[derive(Default)]
struct Reported {
    order: VecDeque<u64>,
    details: HashMap<u64, Vec<String>>,
}

impl Reported {
    fn record(&mut self, scope: u64, detail: String) -> Option<Vec<String>> {
        if !self.details.contains_key(&scope) {
            self.order.push_back(scope);
            if self.order.len() > REPORTED_SCOPE_LIMIT
                && let Some(evicted) = self.order.pop_front()
            {
                self.details.remove(&evicted);
            }
        }
        let details = self.details.entry(scope).or_default();
        if details.len() >= REPORTED_DETAIL_LIMIT || details.contains(&detail) {
            return None;
        }
        details.push(detail);
        Some(details.clone())
    }
}

fn digest(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

struct ImageRuntime {
    providers: Arc<ProviderService>,
    issues: Arc<IssueIntake>,
    handle: Handle,
    messages: Entity<MessageCentre>,
    reported: Reported,
}

impl Global for ImageRuntime {}

pub fn install(
    providers: Arc<ProviderService>,
    issues: Arc<IssueIntake>,
    handle: Handle,
    messages: Entity<MessageCentre>,
    cx: &mut App,
) {
    let reported = Reported::default();
    install_diagram_reports(messages.clone(), cx);
    cx.set_global(ImageRuntime { providers, issues, handle, messages, reported });
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct DescriptionImages {
    scope: Option<DescriptionImageScope>,
}

impl DescriptionImages {
    pub(crate) fn new(
        connection: &str,
        remote_id: &str,
        full_path: &str,
        head_branch: Option<&str>,
    ) -> Self {
        Self {
            scope: Some(DescriptionImageScope::Repository {
                connection: connection.to_owned(),
                remote_id: remote_id.to_owned(),
                full_path: full_path.to_owned(),
                head_branch: head_branch.map(str::to_owned),
            }),
        }
    }

    pub(crate) fn issue(connection: &str, issue_id: &str) -> Self {
        Self {
            scope: Some(DescriptionImageScope::Issue {
                connection: connection.to_owned(),
                issue_id: issue_id.to_owned(),
            }),
        }
    }

    pub(crate) fn wrap(
        self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
    ) -> impl IntoElement {
        Description { scope: self, id: id.into(), text: text.into() }
    }

    fn classify(&self, resource: &Resource) -> Option<DescriptionImage> {
        let Resource::Uri(uri) = resource else { return None };
        self.scope.as_ref()?.classify(uri)
    }

    fn report(&self, loaded: &Option<Loaded>, cx: &mut App) {
        let Some(Err(error)) = loaded else { return };
        let scope = digest(&self.scope);
        let runtime = cx.global_mut::<ImageRuntime>();
        let Some(details) = runtime.reported.record(scope, error.to_string()) else { return };
        let messages = runtime.messages.clone();
        let group = format!("{MESSAGE_GROUP}{scope:x}");
        let key = MessageKey {
            group: group.clone(),
            kind: MessageKind::ImageLoadFailed,
            code: Some(format!("{:x}", digest(&details))),
        };
        cx.defer(move |cx| {
            messages.update(cx, |messages, cx| {
                messages.dismiss_group(&group, cx);
                messages.push_keyed_lines_in(
                    key,
                    MessageSeverity::Error,
                    None,
                    copy::DESCRIPTION_IMAGES_FAILED,
                    &details,
                    cx,
                )
            });
        });
    }

    fn cached(
        &self,
        source: ImageSource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let resource = match source {
            ImageSource::Resource(resource) => resource,
            ImageSource::Render(image) => return Some(image),
            ImageSource::Image(image) => return image.get_render_image(window, cx),
            ImageSource::Custom(_) => return None,
        };
        let loaded = if let Some(image) = self.classify(&resource) {
            let request = Request { scope: self.scope.clone()?, image };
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
        self.report(&loaded, cx);
        loaded?.ok()
    }
}

#[derive(IntoElement)]
struct Description {
    scope: DescriptionImages,
    id: SharedString,
    text: SharedString,
}

struct Parsed {
    segments: Rc<[BodySegment]>,
    preview: Option<Preview>,
}

struct Preview {
    source: Arc<RenderImage>,
    generation: u64,
}

impl RenderOnce for Description {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut hash = DefaultHasher::new();
        (&self.scope, &self.text).hash(&mut hash);
        let text = self.text;
        let state = window.use_keyed_state(
            gpui::ElementId::NamedInteger(self.id.clone(), hash.finish()),
            cx,
            move |_, _| Parsed { segments: body_segments(&text).into(), preview: None },
        );
        let open = state.clone();
        let scope = self.scope.clone();
        let id = self.id;
        let segments = Rc::clone(&state.read(cx).segments);
        let text =
            v_flex().gap_2().children(segments.iter().enumerate().map(|(index, segment)| {
                match segment {
                    BodySegment::Diagram { source } => diagram_block((id.clone(), index), source),
                    BodySegment::Markdown(prose) => {
                        let open = open.clone();
                        let scope = scope.clone();
                        markdown_text((id.clone(), index), prose.clone())
                            .on_image_click(move |source, window, cx| {
                                let Some(source) = scope.cached(source, window, cx) else { return };
                                open.update(cx, |parsed, cx| {
                                    let generation = parsed
                                        .preview
                                        .as_ref()
                                        .map_or(0, |preview| preview.generation.wrapping_add(1));
                                    parsed.preview = Some(Preview { source, generation });
                                    cx.notify();
                                });
                            })
                            .into_any_element()
                    }
                    BodySegment::Suggestion {
                        original,
                        suggested,
                        original_emphases,
                        suggested_emphases,
                    } => {
                        suggestion_block(original, original_emphases, suggested, suggested_emphases)
                            .into_any_element()
                    }
                }
            }));
        let body = image_cache(self.scope).w_full().child(text);
        let Some(preview) = &state.read(cx).preview else { return body.into_any_element() };
        let source = preview.source.clone();
        let extent = source.size(0);
        let size = (u32::from(extent.width) as f32, u32::from(extent.height) as f32);
        let key =
            gpui::ElementId::NamedInteger(format!("{id}-image-preview").into(), preview.generation);
        let closed = open.clone();
        v_flex()
            .child(FullSizeView {
                id: key,
                inline: body.into_any_element(),
                size,
                title: copy::FULL_SIZE_IMAGE.into(),
                source: None,
                content: Rc::new(move |scale| div_image(source.clone(), size, scale)),
                opens_on_click: false,
                open_on_mount: true,
                inset_px: theme::DIAGRAM_EXPAND_ICON_INSET_PX,
                on_close: Some(Rc::new(move |cx| {
                    closed.update(cx, |parsed, cx| {
                        parsed.preview = None;
                        cx.notify();
                    });
                })),
            })
            .into_any_element()
    }
}

fn div_image(source: Arc<RenderImage>, size: (f32, f32), scale: f32) -> gpui::AnyElement {
    gpui::div()
        .w(px(size.0 * scale))
        .h(px(size.1 * scale))
        .child(img(ImageSource::Render(source)).size_full().object_fit(ObjectFit::Contain))
        .into_any_element()
}

impl ImageCacheProvider for DescriptionImages {
    fn provide(&mut self, _: &mut Window, cx: &mut App) -> AnyImageCache {
        cx.new(|_| Document { scope: self.clone(), images: HashSet::new() }).into()
    }
}

struct Document {
    scope: DescriptionImages,
    images: HashSet<DescriptionImage>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Request {
    scope: DescriptionImageScope,
    image: DescriptionImage,
}

struct Slot {
    loaded: Instant,
    touched: Instant,
    bytes: usize,
}

#[derive(Default)]
struct Recent(Lru<Request, Slot>);

impl Global for Recent {}

impl Recent {
    fn touch(&mut self, request: &Request) -> Vec<Request> {
        let now = Instant::now();
        let expired = match self.0.touch(request) {
            Some(slot) if slot.loaded.elapsed() < CACHE_TTL => {
                slot.touched = now;
                return Vec::new();
            }
            Some(_) => true,
            None => false,
        };
        self.0.remove(request);
        self.0.insert(request.clone(), Slot { loaded: now, touched: now, bytes: 0 });
        let mut evicted = self.0.trim(MAX_CACHED_IMAGES);
        if expired {
            evicted.push(request.clone());
        }
        evicted
    }

    fn record(&mut self, request: &Request, bytes: usize) -> Vec<Request> {
        let Some(slot) = self.0.touch(request) else { return Vec::new() };
        if slot.bytes == bytes {
            return Vec::new();
        }
        slot.bytes = bytes;
        self.0.trim_bytes(
            PICTURE_BYTE_BUDGET,
            |slot| slot.bytes,
            |slot| slot.touched.elapsed() < PICTURE_ACTIVE_WINDOW,
        )
    }
}

fn evict(evicted: &Request, window: &mut Window, cx: &mut App) {
    if let Some(Ok(rendered)) = window.get_asset::<Request>(evicted, cx) {
        cx.drop_image(rendered, Some(window));
    }
    cx.remove_asset::<Request>(evicted);
}

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

fn unavailable() -> ImageCacheError {
    ImageCacheError::Asset(copy::IMAGE_LOAD_FAILED.into())
}

fn over_limit() -> ImageCacheError {
    ImageCacheError::Asset(copy::DESCRIPTION_IMAGE_LIMIT.into())
}

impl ImageCache for Document {
    fn load(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Loaded> {
        let loaded = self.fetch(resource, window, cx);
        self.scope.report(&loaded, cx);
        loaded
    }
}

impl Document {
    fn fetch(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Loaded> {
        let Some(image) = self.scope.classify(resource) else {
            return window.use_asset::<ImgResourceLoader>(resource, cx);
        };
        if !self.images.contains(&image) && self.images.len() >= MAX_DESCRIPTION_IMAGES {
            return Some(Err(over_limit()));
        }
        self.images.insert(image.clone());
        let request = Request { scope: self.scope.scope.clone()?, image };
        for evicted in cx.default_global::<Recent>().touch(&request) {
            evict(&evicted, window, cx);
        }
        let loaded = window.use_asset::<Request>(&request, cx);
        if let Some(Ok(rendered)) = &loaded {
            let bytes = rendered_bytes(rendered);
            for evicted in cx.default_global::<Recent>().record(&request, bytes) {
                evict(&evicted, window, cx);
            }
        }
        loaded
    }
}

impl Asset for Request {
    type Source = Self;
    type Output = Loaded;

    fn load(request: Request, cx: &mut App) -> impl Future<Output = Loaded> + Send + 'static {
        let renderer = cx.svg_renderer();
        let runtime = cx.try_global::<ImageRuntime>().map(|runtime| {
            (Arc::clone(&runtime.providers), Arc::clone(&runtime.issues), runtime.handle.clone())
        });
        async move {
            let (providers, issues, handle) = runtime.ok_or_else(unavailable)?;
            let bytes = run_read_on(&handle, async move {
                request.scope.load(&providers, &issues, &request.image).await
            })
            .await
            .map_err(|error| ImageCacheError::Asset(failure_detail(&error).into()))?;
            Image::from_bytes(ImageFormat::Png, bytes).to_image_data(renderer).map_err(Into::into)
        }
    }
}
