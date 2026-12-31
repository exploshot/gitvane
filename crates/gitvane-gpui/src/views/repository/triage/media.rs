use super::RepositoryView;
use crate::atoms::{muted_text, secondary_button};
use crate::jobs::{BackgroundJobs, track};
use crate::messages::MessageCentre;
use crate::molecules::content_layout as layout;
use crate::organisms::FullSizeView;
use crate::runtime::{RepositoryRuntime, jira_media::previewable};
use crate::views::open_external;
use crate::{copy, theme};
use gpui::{
    App, Context, Div, Entity, Image, ImageFormat, ObjectFit, RenderImage, Task, Window, div, img,
    prelude::*, px,
};
use gpui_base::v_flex;
use shared_types::{JiraAttachment, TrackerConnection, TrackerIssuePreview};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const AUTO_IMAGES: usize = 3;
const PREVIEW_DELAY: Duration = Duration::from_millis(180);
const THUMB_HEIGHT: f32 = 200.0;
const PREVIEW_SIZE: (f32, f32) = (640.0, 400.0);

impl RepositoryView {
    pub(super) fn attachment_list(
        &self,
        issue: &TrackerIssuePreview,
        attachments: &[JiraAttachment],
        cx: &mut Context<Self>,
    ) -> Div {
        let connection = self
            .triage
            .connections
            .iter()
            .find(|c| c.connection_id == issue.connection_id)
            .or_else(|| self.issues.tracker_connection(&issue.connection_id));
        let mut automatic = AUTO_IMAGES;
        let mut files = layout::column(layout::NORMAL);
        for (i, file) in attachments.iter().enumerate() {
            let mut card = layout::column(layout::COMPACT).w_full();
            let label = copy::attachment_label(&file.filename, file.size);
            if let Some(connection) = connection {
                if previewable(&file.filename, file.size) {
                    let auto = automatic > 0;
                    if auto {
                        automatic -= 1;
                    }
                    card = card.child(Preview {
                        key: format!(
                            "jira-media-{}-{}-{}-{}",
                            connection.base_url, connection.connection_id, issue.issue_id, file.id
                        ),
                        runtime: self.runtime.clone(),
                        connection: connection.clone(),
                        id: file.id.clone(),
                        filename: file.filename.clone(),
                        label,
                        jobs: self.jobs.clone(),
                        messages: self.messages.clone(),
                        auto,
                        thumbnail: file.thumbnail_png.clone(),
                    });
                    files = files.child(card);
                    continue;
                } else if let Some(bytes) = &file.thumbnail_png {
                    card = card.child(thumbnail(bytes.clone()));
                }
                let id = file.id.clone();
                let origin = connection.clone();
                card = card.child(secondary_button(
                    ("jira-attachment", i),
                    label,
                    cx.listener(move |this, _, _, cx| {
                        let url = providers::jira::attachment_url(&origin, &id);
                        open_external(
                            url.map(Some),
                            copy::ATTACHMENT_OPEN_FAILED.as_str(),
                            &this.messages,
                            None,
                            cx,
                        );
                    }),
                ));
            } else {
                if let Some(bytes) = &file.thumbnail_png {
                    card = card.child(thumbnail(bytes.clone()));
                }
                card = card.child(muted_text(label));
            }
            files = files.child(card);
        }
        files
    }
}

fn thumbnail(bytes: Vec<u8>) -> impl IntoElement {
    img(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
        .w_full()
        .h(px(THUMB_HEIGHT))
        .object_fit(ObjectFit::ScaleDown)
}

#[derive(IntoElement)]
struct Preview {
    key: String,
    runtime: RepositoryRuntime,
    connection: TrackerConnection,
    id: String,
    filename: String,
    label: String,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    auto: bool,
    thumbnail: Option<Vec<u8>>,
}

impl RenderOnce for Preview {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = self.key.clone();
        let state =
            window.use_keyed_state(key.clone(), cx, |_, cx| cx.new(|cx| Player::new(self, cx)));
        div().id(key).w_full().child(state.read(cx).clone())
    }
}

struct Player {
    open: bool,
    source: Preview,
    image: Option<Arc<RenderImage>>,
    task: Option<Task<()>>,
    failed: bool,
}

impl Player {
    fn new(source: Preview, cx: &mut Context<Self>) -> Self {
        cx.on_release(|player, cx| player.clear(cx)).detach();
        let mut player = Self { open: false, source, image: None, task: None, failed: false };
        if player.source.auto {
            player.start(cx);
        }
        player
    }

    fn clear(&mut self, cx: &mut App) {
        self.task = None;
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.clear(cx);
        self.failed = false;
        let Preview { runtime, connection, id, jobs, messages, .. } = &self.source;
        let (runtime, connection, id) = (runtime.clone(), connection.clone(), id.clone());
        let (jobs, messages) = (jobs.clone(), messages.clone());
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            let loading = runtime.jira_media(connection, id);
            let outcome =
                track(&jobs, &messages, copy::JOB_LOADING_JIRA_ATTACHMENT, loading, cx).await;
            if let Some(player) = this.upgrade() {
                player.update(cx, |player, cx| {
                    match outcome {
                        Ok(frame) => player.image = Some(frame),
                        Err(_) => player.failed = true,
                    }
                    player.task = None;
                    cx.notify();
                });
            }
        }));
    }
}

impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = div().w_full().h(px(THUMB_HEIGHT)).overflow_hidden();
        let preview = match (&self.image, &self.source.thumbnail) {
            (Some(image), _) => {
                preview.child(img(image.clone()).size_full().object_fit(ObjectFit::Contain))
            }
            (None, Some(bytes)) => preview.child(thumbnail(bytes.clone())),
            (None, None) => preview,
        };
        let size = match &self.image {
            Some(image) => {
                let size = image.size(0);
                (size.width.0 as f32, size.height.0 as f32)
            }
            None => PREVIEW_SIZE,
        };
        let image = self.image.clone();
        let failed = self.failed;
        let player = cx.entity();
        let modal =
            self.open.then(|| FullSizeView {
                id: self.source.key.clone().into(),
                inline: div().into_any_element(),
                content: Rc::new(move |scale| {
                    div()
                        .w(px(size.0 * scale))
                        .h(px(size.1 * scale))
                        .children(image.as_ref().map(|image| {
                            img(image.clone()).size_full().object_fit(ObjectFit::Contain)
                        }))
                        .when(failed, |content| content.child(muted_text(copy::IMAGE_LOAD_FAILED)))
                        .into_any_element()
                }),
                size,
                title: self.source.filename.clone().into(),
                source: None,
                opens_on_click: false,
                open_on_mount: true,
                inset_px: theme::DIAGRAM_EXPAND_ICON_INSET_PX,
                on_close: Some(Rc::new(move |cx| {
                    player.update(cx, |player, cx| {
                        player.open = false;
                        cx.notify();
                    });
                })),
            });
        div()
            .w_full()
            .child(v_flex().w_full().gap_1().child(preview).child(secondary_button(
                "media-preview",
                if self.failed { copy::RETRY.to_owned() } else { self.source.label.clone() },
                cx.listener(|player, _, _, cx| {
                    player.open = true;
                    if player.image.is_none() && player.task.is_none() {
                        player.start(cx);
                    }
                    cx.notify();
                }),
            )))
            .children(modal.map(|modal| div().absolute().child(modal)))
    }
}
