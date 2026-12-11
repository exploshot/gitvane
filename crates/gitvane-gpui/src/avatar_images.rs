use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, AsyncApp, Context, Entity, Global, Image, ImageFormat, RenderImage,
    SvgRenderer, WeakEntity,
};
use providers::avatar::{
    AvatarFetch, AvatarFetcher, AvatarHosts, AvatarImage, AvatarOrigin, AvatarUnavailable,
};
use shared_errors::{Error, Result};
use tokio::runtime::Handle;

use crate::atoms::AvatarSource;
use crate::copy;
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::runtime::run_on;
use crate::theme;

const AVATAR_PIXEL_RATIO: f32 = 2.0;
const AVATAR_MAX_EDGE_PX: u32 = (AVATAR_PIXEL_RATIO * theme::ACCOUNT_AVATAR_PX) as u32;
const SLOT_BYTE_LIMIT: usize = 16 * 1024 * 1024;
const OTHER_SLOT_LIMIT: usize = 512;
const REPORTED_LIMIT: usize = 64;
const MAX_ATTEMPTS: u32 = 3;
const RETRY_BACKOFF: Duration = Duration::from_secs(2);
const FAILURE_COOLDOWN: Duration = Duration::from_secs(60);
const REFRESH_COALESCE: Duration = Duration::from_millis(50);

struct Lru<V> {
    entries: HashMap<String, (u64, V)>,
    order: BTreeMap<u64, String>,
    tick: u64,
}

impl<V> Lru<V> {
    fn new() -> Self {
        Self { entries: HashMap::new(), order: BTreeMap::new(), tick: 0 }
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    fn touch(&mut self, key: &str) -> Option<&V> {
        let tick = self.next_tick();
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.0);
        entry.0 = tick;
        self.order.insert(tick, key.to_owned());
        Some(&entry.1)
    }

    fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    fn insert(&mut self, key: String, value: V) -> Option<V> {
        let replaced = self.remove(&key);
        let tick = self.next_tick();
        self.order.insert(tick, key.clone());
        self.entries.insert(key, (tick, value));
        replaced
    }

    fn remove(&mut self, key: &str) -> Option<V> {
        let (tick, value) = self.entries.remove(key)?;
        self.order.remove(&tick);
        Some(value)
    }

    fn pop_oldest(&mut self) -> Option<(String, V)> {
        let (_, key) = self.order.pop_first()?;
        let (_, value) = self.entries.remove(&key)?;
        Some((key, value))
    }

    fn trim(&mut self, limit: usize) {
        for _ in 0..self.entries.len().saturating_sub(limit) {
            self.pop_oldest();
        }
    }
}

struct ReadyImage {
    image: Arc<RenderImage>,
    bytes: usize,
}

enum Settled {
    Failed { retry_at: Instant },
    Unavailable,
}

enum Fetched {
    Image { image: Arc<RenderImage>, bytes: usize },
    Unavailable(AvatarUnavailable),
}

struct AvatarImages {
    fetcher: Arc<AvatarFetcher>,
    handle: Handle,
    messages: Entity<MessageCentre>,
    ready: Lru<ReadyImage>,
    ready_bytes: usize,
    others: Lru<Settled>,
    pending: HashSet<String>,
    reported: Lru<()>,
    refresh_queued: bool,
}

struct AvatarStore(Entity<AvatarImages>);

impl Global for AvatarStore {}

pub fn install(
    fetcher: Arc<AvatarFetcher>,
    handle: Handle,
    messages: Entity<MessageCentre>,
    cx: &mut App,
) {
    let images = cx.new(|_| AvatarImages {
        fetcher,
        handle,
        messages,
        ready: Lru::new(),
        ready_bytes: 0,
        others: Lru::new(),
        pending: HashSet::new(),
        reported: Lru::new(),
        refresh_queued: false,
    });
    cx.set_global(AvatarStore(images));
}

pub fn resolve(source: &AvatarSource, cx: &mut App) -> Option<Arc<RenderImage>> {
    match &source.origin {
        AvatarOrigin::Unavailable(reason) => {
            let store = cx.try_global::<AvatarStore>()?.0.clone();
            store.update(cx, |images, cx| images.report_origin(unavailable_detail(*reason), cx));
            None
        }
        AvatarOrigin::Permitted(hosts) => {
            let store = cx.try_global::<AvatarStore>()?.0.clone();
            store.update(cx, |images, cx| images.request(&source.url, hosts, cx))
        }
    }
}

fn unavailable_detail(reason: AvatarUnavailable) -> &'static str {
    match reason {
        AvatarUnavailable::ConnectionUnavailable => copy::AVATAR_CONNECTION_UNAVAILABLE,
        AvatarUnavailable::ConnectionUrlInvalid => copy::AVATAR_CONNECTION_URL_INVALID,
        AvatarUnavailable::UrlInvalid => copy::AVATAR_URL_INVALID,
        AvatarUnavailable::HostNotPermitted => copy::AVATAR_HOST_NOT_PERMITTED,
        AvatarUnavailable::RedirectRefused => copy::AVATAR_REDIRECT_REFUSED,
        AvatarUnavailable::Refused => copy::AVATAR_REFUSED,
        AvatarUnavailable::InvalidImage => copy::AVATAR_INVALID_IMAGE,
    }
}

impl AvatarImages {
    fn report_origin(&mut self, detail: &'static str, cx: &mut Context<Self>) {
        if !self.reported.contains(detail) {
            self.report("", detail, cx);
        }
    }

    fn report(&mut self, host: &str, detail: &str, cx: &mut Context<Self>) {
        let group = format!("{host}{detail}");
        if self.reported.touch(&group).is_some() {
            return;
        }
        self.reported.insert(group.clone(), ());
        self.reported.trim(REPORTED_LIMIT);
        let summary = match host.is_empty() {
            true => copy::AVATAR_LOAD_FAILED.to_owned(),
            false => copy::avatar_fetch_failed(host),
        };
        let key = MessageKey::bare(group, MessageKind::AvatarFetchFailed);
        let detail = detail.to_owned();
        let messages = self.messages.clone();
        cx.defer(move |cx| {
            messages.update(cx, |messages, cx| messages.push_keyed(key, summary, Some(detail), cx));
        });
    }

    fn request(
        &mut self,
        url: &str,
        hosts: &AvatarHosts,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        if let Some(ready) = self.ready.touch(url) {
            return Some(Arc::clone(&ready.image));
        }
        if self.pending.contains(url) {
            return None;
        }
        match self.others.touch(url) {
            Some(Settled::Unavailable) => return None,
            Some(Settled::Failed { retry_at }) if Instant::now() < *retry_at => return None,
            Some(Settled::Failed { .. }) | None => {}
        }
        self.pending.insert(url.to_owned());
        self.fetch(url.to_owned(), hosts.clone(), 1, cx);
        None
    }

    fn fetch(&mut self, url: String, hosts: AvatarHosts, attempt: u32, cx: &mut Context<Self>) {
        let fetcher = Arc::clone(&self.fetcher);
        let renderer = cx.svg_renderer();
        let fetching = {
            let (url, hosts) = (url.clone(), hosts.clone());
            run_on(&self.handle, async move {
                match fetcher.fetch(&url, &hosts, AVATAR_MAX_EDGE_PX).await? {
                    AvatarFetch::Unavailable(reason) => Ok(Fetched::Unavailable(reason)),
                    AvatarFetch::Image(fetched) => decode(fetched, renderer).await,
                }
            })
        };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = fetching.await;
            let Some(images) = this.upgrade() else {
                return;
            };
            images.update(cx, |images, cx| images.settle(url, hosts, attempt, outcome, cx));
        })
        .detach();
    }

    fn settle(
        &mut self,
        url: String,
        hosts: AvatarHosts,
        attempt: u32,
        outcome: Result<Fetched>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Fetched::Image { image, bytes }) => self.store(url, image, bytes, cx),
            Ok(Fetched::Unavailable(reason)) => {
                self.report(hosts.connection_host(), unavailable_detail(reason), cx);
                self.park(url, Settled::Unavailable);
            }
            Err(_) if attempt < MAX_ATTEMPTS => self.retry(url, hosts, attempt, cx),
            Err(error) => self.fail(url, hosts.connection_host(), &error.to_string(), cx),
        }
    }

    fn retry(&mut self, url: String, hosts: AvatarHosts, attempt: u32, cx: &mut Context<Self>) {
        let backoff = RETRY_BACKOFF * (1 << (attempt - 1));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(backoff).await;
            let Some(images) = this.upgrade() else {
                return;
            };
            images.update(cx, |images, cx| images.fetch(url, hosts, attempt + 1, cx));
        })
        .detach();
    }

    fn fail(&mut self, url: String, host: &str, detail: &str, cx: &mut Context<Self>) {
        self.report(host, detail, cx);
        self.park(url, Settled::Failed { retry_at: Instant::now() + FAILURE_COOLDOWN });
    }

    fn park(&mut self, url: String, slot: Settled) {
        self.pending.remove(&url);
        self.others.insert(url, slot);
        self.others.trim(OTHER_SLOT_LIMIT);
    }

    fn store(
        &mut self,
        url: String,
        image: Arc<RenderImage>,
        bytes: usize,
        cx: &mut Context<Self>,
    ) {
        self.pending.remove(&url);
        self.others.remove(&url);
        if let Some(replaced) = self.ready.insert(url, ReadyImage { image, bytes }) {
            self.ready_bytes -= replaced.bytes;
            cx.drop_image(replaced.image, None);
        }
        self.ready_bytes += bytes;
        while let Some(evicted) = self.pop_over_budget() {
            cx.drop_image(evicted.image, None);
        }
        self.queue_refresh(cx);
    }

    fn queue_refresh(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.refresh_queued, true) {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(REFRESH_COALESCE).await;
            let Some(images) = this.upgrade() else {
                return;
            };
            images.update(cx, |images, cx| {
                images.refresh_queued = false;
                cx.refresh_windows();
            });
        })
        .detach();
    }

    fn pop_over_budget(&mut self) -> Option<ReadyImage> {
        if self.ready_bytes <= SLOT_BYTE_LIMIT {
            return None;
        }
        let (_, evicted) = self.ready.pop_oldest()?;
        self.ready_bytes -= evicted.bytes;
        Some(evicted)
    }
}

async fn decode(fetched: AvatarImage, renderer: SvgRenderer) -> Result<Fetched> {
    let decoded = tokio::task::spawn_blocking(move || {
        Image::from_bytes(ImageFormat::Png, fetched.png_bytes).to_image_data(renderer)
    })
    .await
    .map_err(|_| Error::Ipc { detail: copy::AVATAR_DECODE_FAILED.to_owned() })?;
    Ok(match decoded {
        Ok(image) => {
            let bytes = (0..image.frame_count())
                .filter_map(|frame| image.as_bytes(frame))
                .map(<[u8]>::len)
                .sum();
            Fetched::Image { image, bytes }
        }
        Err(_) => Fetched::Unavailable(AvatarUnavailable::InvalidImage),
    })
}
