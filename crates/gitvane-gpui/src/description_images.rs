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
    AnyImageCache, App, AppContext, Asset, Entity, FocusHandle, Global, Image, ImageCache,
    ImageCacheError, ImageCacheProvider, ImageFormat, ImageSource, ImgResourceLoader, IntoElement,
    ObjectFit, ParentElement, RenderImage, Resource, SharedString, Styled, Window, anchored,
    deferred, image_cache, img, prelude::*, rgb,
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
    molecules::{FocusTrap, diagram_block, dismissable_overlay, suggestion_block},
    runtime::run_read_on,
    theme,
};

const MAX_DESCRIPTION_IMAGES: usize = 12;
const VISIBLE_DESCRIPTIONS: usize = 2;
const MAX_CACHED_IMAGES: usize = MAX_DESCRIPTION_IMAGES * VISIBLE_DESCRIPTIONS;
const BYTES_PER_MIB: usize = 1024 * 1024;
const CACHED_BYTE_BUDGET: usize = 192 * BYTES_PER_MIB;
const ACTIVE_WINDOW: Duration = Duration::from_secs(10);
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
    ) -> Option<ImageSource> {
        let ImageSource::Resource(resource) = source else { return Some(source) };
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
        loaded?.ok().map(ImageSource::Render)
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
    source: ImageSource,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

fn dismiss(state: &Entity<Parsed>, window: &mut Window, cx: &mut App) {
    state.update(cx, |parsed, cx| {
        if let Some(previous) = parsed.preview.take().and_then(|item| item.previous) {
            window.focus(&previous, cx);
        }
        cx.notify();
    });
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
                                    let focus = cx.focus_handle();
                                    let previous = window.focused(cx);
                                    window.focus(&focus, cx);
                                    parsed.preview = Some(Preview { source, focus, previous });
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
        let Some(preview) = &state.read(cx).preview else { return body };
        let keyboard = state.clone();
        let viewport = window.viewport_size();
        let overlay = dismissable_overlay(
            img(preview.source.clone())
                .max_w(viewport.width)
                .max_h(viewport.height)
                .object_fit(ObjectFit::Contain),
            move |_, window, cx| dismiss(&state, window, cx),
        )
        .relative()
        .w(viewport.width)
        .h(viewport.height)
        .bg(rgb(theme::palette().surface))
        .trap_focus(&preview.focus)
        .on_escape(move |_, window, cx| dismiss(&keyboard, window, cx));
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
            CACHED_BYTE_BUDGET,
            |slot| slot.bytes,
            |slot| slot.touched.elapsed() < ACTIVE_WINDOW,
        )
    }
}

fn rendered_bytes(rendered: &RenderImage) -> usize {
    (0..rendered.frame_count()).filter_map(|frame| rendered.as_bytes(frame)).map(<[u8]>::len).sum()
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
