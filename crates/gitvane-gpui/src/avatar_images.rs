use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Context, Entity, Global, Image, ImageFormat, ImageSource, WeakEntity};
use providers::avatar::{
    AvatarFetch, AvatarFetcher, AvatarFormat, AvatarHosts, AvatarImage, AvatarOrigin,
};
use shared_errors::Result;
use tokio::runtime::Handle;

use crate::atoms::AvatarSource;
use crate::copy;
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::runtime::run_on;

const SLOT_BYTE_LIMIT: usize = 16 * 1024 * 1024;
const MAX_ATTEMPTS: u32 = 3;
const RETRY_BACKOFF: Duration = Duration::from_secs(2);
const FAILURE_COOLDOWN: Duration = Duration::from_secs(60);

enum Slot {
    Pending,
    Ready { image: Arc<Image>, bytes: usize, sequence: u64 },
    Failed { retry_at: Instant },
    Unavailable,
}

struct AvatarImages {
    fetcher: Arc<AvatarFetcher>,
    handle: Handle,
    messages: Entity<MessageCentre>,
    slots: HashMap<String, Slot>,
    next_sequence: u64,
    reported_hosts: HashSet<String>,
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
        slots: HashMap::new(),
        next_sequence: 0,
        reported_hosts: HashSet::new(),
    });
    cx.set_global(AvatarStore(images));
}

pub fn resolve(source: &AvatarSource, cx: &mut App) -> Option<Arc<Image>> {
    match &source.origin {
        AvatarOrigin::Unavailable(_) => None,
        AvatarOrigin::Permitted(hosts) => {
            let store = cx.try_global::<AvatarStore>()?.0.clone();
            store.update(cx, |images, cx| images.request(&source.url, hosts, cx))
        }
    }
}

impl AvatarImages {
    fn request(
        &mut self,
        url: &str,
        hosts: &AvatarHosts,
        cx: &mut Context<Self>,
    ) -> Option<Arc<Image>> {
        match self.slots.get(url) {
            Some(Slot::Ready { image, .. }) => return Some(Arc::clone(image)),
            Some(Slot::Pending | Slot::Unavailable) => return None,
            Some(Slot::Failed { retry_at }) if Instant::now() < *retry_at => return None,
            Some(Slot::Failed { .. }) | None => {}
        }
        self.slots.insert(url.to_owned(), Slot::Pending);
        self.fetch(url.to_owned(), hosts.clone(), 1, cx);
        None
    }

    fn fetch(&mut self, url: String, hosts: AvatarHosts, attempt: u32, cx: &mut Context<Self>) {
        let fetcher = Arc::clone(&self.fetcher);
        let fetching = {
            let (url, hosts) = (url.clone(), hosts.clone());
            run_on(&self.handle, async move { fetcher.fetch(&url, &hosts).await })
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
        outcome: Result<AvatarFetch>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(AvatarFetch::Image(fetched)) => self.store(url, fetched, cx),
            Ok(AvatarFetch::Unavailable(_)) => {
                self.slots.insert(url, Slot::Unavailable);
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
        self.slots.insert(url, Slot::Failed { retry_at: Instant::now() + FAILURE_COOLDOWN });
        if self.reported_hosts.insert(host.to_owned()) {
            let key = MessageKey::bare(host.to_owned(), MessageKind::AvatarFetchFailed);
            let summary = copy::avatar_fetch_failed(host);
            self.messages.update(cx, |messages, cx| {
                messages.push_keyed(key, summary, Some(detail.to_owned()), cx)
            });
        }
    }

    fn store(&mut self, url: String, fetched: AvatarImage, cx: &mut Context<Self>) {
        let format = match fetched.format {
            AvatarFormat::Png => ImageFormat::Png,
            AvatarFormat::Jpeg => ImageFormat::Jpeg,
        };
        let bytes = fetched.bytes.len();
        let image = Arc::new(Image::from_bytes(format, fetched.bytes));
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.slots.insert(url, Slot::Ready { image, bytes, sequence });
        while self.ready_bytes() > SLOT_BYTE_LIMIT {
            let Some(evicted) = self.take_oldest_ready() else {
                break;
            };
            ImageSource::from(evicted).remove_asset(cx);
        }
        cx.refresh_windows();
    }

    fn ready_bytes(&self) -> usize {
        self.slots
            .values()
            .map(|slot| match slot {
                Slot::Ready { bytes, .. } => *bytes,
                _ => 0,
            })
            .sum()
    }

    fn take_oldest_ready(&mut self) -> Option<Arc<Image>> {
        let (_, oldest) = self
            .slots
            .iter()
            .filter_map(|(url, slot)| match slot {
                Slot::Ready { sequence, .. } => Some((*sequence, url.clone())),
                _ => None,
            })
            .min_by_key(|(sequence, _)| *sequence)?;
        match self.slots.remove(&oldest)? {
            Slot::Ready { image, .. } => Some(image),
            _ => None,
        }
    }
}
