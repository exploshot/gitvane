use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, AsyncApp, Context, Entity, Global, Image, ImageFormat, WeakEntity};
use providers::avatar::{AvatarFetcher, AvatarFormat, AvatarImage};
use shared_errors::Result;
use tokio::runtime::Handle;

use crate::atoms::AvatarSource;
use crate::copy;
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::runtime::run_on;

const SLOT_LIMIT: usize = 512;

enum Slot {
    Pending,
    Ready(Arc<Image>),
    Failed,
}

struct AvatarImages {
    fetcher: Arc<AvatarFetcher>,
    handle: Handle,
    messages: Entity<MessageCentre>,
    slots: HashMap<String, Slot>,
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
        reported_hosts: HashSet::new(),
    });
    cx.set_global(AvatarStore(images));
}

pub fn resolve(source: &AvatarSource, cx: &mut App) -> Option<Arc<Image>> {
    let store = cx.try_global::<AvatarStore>()?.0.clone();
    store.update(cx, |images, cx| images.request(source, cx))
}

impl AvatarImages {
    fn request(&mut self, source: &AvatarSource, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        match self.slots.get(&source.url) {
            Some(Slot::Ready(image)) => return Some(Arc::clone(image)),
            Some(Slot::Pending | Slot::Failed) => return None,
            None => {}
        }
        if self.slots.len() >= SLOT_LIMIT {
            self.slots.clear();
        }
        self.slots.insert(source.url.clone(), Slot::Pending);
        let fetcher = Arc::clone(&self.fetcher);
        let fetching = {
            let source = source.clone();
            run_on(
                &self.handle,
                async move { fetcher.fetch(&source.url, &source.instance_host).await },
            )
        };
        let source = source.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = fetching.await;
            let Some(images) = this.upgrade() else {
                return;
            };
            images.update(cx, |images, cx| images.settle(&source, outcome, cx));
        })
        .detach();
        None
    }

    fn settle(
        &mut self,
        source: &AvatarSource,
        outcome: Result<Arc<AvatarImage>>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(fetched) => {
                let format = match fetched.format {
                    AvatarFormat::Png => ImageFormat::Png,
                    AvatarFormat::Jpeg => ImageFormat::Jpeg,
                };
                let image = Arc::new(Image::from_bytes(format, fetched.bytes.clone()));
                self.slots.insert(source.url.clone(), Slot::Ready(image));
                cx.refresh_windows();
            }
            Err(error) => {
                self.slots.insert(source.url.clone(), Slot::Failed);
                if self.reported_hosts.insert(source.instance_host.clone()) {
                    let key = MessageKey::bare(
                        source.instance_host.clone(),
                        MessageKind::AvatarFetchFailed,
                    );
                    let summary = copy::avatar_fetch_failed(&source.instance_host);
                    self.messages.update(cx, |messages, cx| {
                        messages.push_keyed(key, summary, Some(error.to_string()), cx)
                    });
                }
            }
        }
    }
}
