use super::RepositoryView;
use crate::atoms::{muted_text, secondary_button};
use crate::element_ids::KEY_ESCAPE;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::MessageCentre;
use crate::molecules::FocusTrap;
use crate::molecules::content_layout as layout;
use crate::runtime::{RepositoryRuntime, jira_media::previewable};
use crate::views::open_external;
use crate::{copy, theme};
use gpui::{
    App, Context, Div, Entity, FocusHandle, Image, ImageFormat, KeyDownEvent, ObjectFit,
    RenderImage, Task, Window, anchored, deferred, div, img, prelude::*, px, rgb,
};
use gpui_base::{h_flex, v_flex};
use shared_types::{JiraAttachment, TrackerConnection, TrackerIssuePreview};
use std::sync::Arc;
use std::time::Duration;

const OVERLAY_PRIORITY: usize = 2;
const AUTO_IMAGES: usize = 3;
const PREVIEW_DELAY: Duration = Duration::from_millis(180);
const THUMB_HEIGHT: f32 = 200.0;
const MAX_HEIGHT: f32 = 760.0;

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
                        jobs: self.jobs.clone(),
                        messages: self.messages.clone(),
                        auto,
                        thumbnail: file.thumbnail_png.clone(),
                    });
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
                            copy::ATTACHMENT_OPEN_FAILED,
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
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    auto: bool,
    thumbnail: Option<Vec<u8>>,
}

impl RenderOnce for Preview {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = self.key.clone();
        let state = window.use_keyed_state(key.clone(), cx, |window, cx| {
            cx.new(|cx| Player::new(self, window, cx))
        });
        div().id(key).w_full().child(state.read(cx).clone())
    }
}

struct Fullscreen {
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    entered: bool,
}

struct Player {
    fullscreen: Option<Fullscreen>,
    source: Preview,
    image: Option<Arc<RenderImage>>,
    task: Option<Task<()>>,
    failed: bool,
}

impl Player {
    fn new(source: Preview, window: &Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|player, cx| player.clear(cx)).detach();
        cx.on_release_in(window, |player, window, _| {
            player.leave_fullscreen(window);
        })
        .detach();
        let mut player = Self { fullscreen: None, source, image: None, task: None, failed: false };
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

    fn enter_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let entered = !window.is_fullscreen();
        self.fullscreen =
            Some(Fullscreen { focus: focus.clone(), previous: window.focused(cx), entered });
        window.focus(&focus, cx);
        if entered {
            window.toggle_fullscreen();
        }
        if self.image.is_none() && self.task.is_none() && !self.failed {
            self.start(cx);
        }
        cx.notify();
    }

    fn leave_fullscreen(&mut self, window: &Window) -> Option<FocusHandle> {
        let state = self.fullscreen.take()?;
        if state.entered && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        state.previous
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.leave_fullscreen(window) {
            window.focus(&previous, cx);
        }
        cx.notify();
    }

    fn controls(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = layout::wrap(layout::NORMAL).items_center().items_center().flex_none();
        if self.task.is_none() && (self.failed || self.image.is_none()) {
            let label = if self.failed { copy::RETRY } else { copy::MEDIA_SHOW };
            panel = panel.child(secondary_button(
                "media-start",
                label,
                cx.listener(|player, _, _, cx| {
                    player.start(cx);
                    cx.notify();
                }),
            ));
        }
        panel
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = v_flex().w_full().gap_1().relative();
        if let Some(image) = &self.image {
            let size = image.size(0);
            panel = panel.child(
                div()
                    .w_full()
                    .flex_none()
                    .aspect_ratio(size.width.0 as f32 / size.height.0 as f32)
                    .max_h(px(MAX_HEIGHT))
                    .child(img(image.clone()).size_full().object_fit(ObjectFit::Contain)),
            );
        } else if let Some(bytes) = &self.source.thumbnail {
            panel = panel.child(thumbnail(bytes.clone()));
        }
        let controls = self.controls(cx);
        let Some(state) = &self.fullscreen else {
            return panel.child(controls.child(secondary_button(
                "media-fullscreen",
                copy::MEDIA_FULLSCREEN,
                cx.listener(|player, _, window, cx| player.enter_fullscreen(window, cx)),
            )));
        };
        let viewport = window.viewport_size();
        let mut stage = div().flex_1().min_h_0().w_full().overflow_hidden();
        if let Some(image) = &self.image {
            stage = stage.child(img(image.clone()).size_full().object_fit(ObjectFit::Contain));
        } else if let Some(bytes) = &self.source.thumbnail {
            stage = stage.child(
                img(Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone())))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        }
        let header = h_flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .child(muted_text(self.source.filename.clone()).flex_1().min_w_0().truncate())
            .child(secondary_button(
                "media-close",
                copy::MEDIA_CLOSE,
                cx.listener(|player, _, window, cx| player.close(window, cx)),
            ));
        let overlay = v_flex()
            .w(viewport.width)
            .h(viewport.height)
            .flex_none()
            .bg(rgb(theme::palette().surface))
            .occlude()
            .trap_focus(&state.focus)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|player, event: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                if event.keystroke.key == KEY_ESCAPE {
                    player.close(window, cx);
                }
            }))
            .child(header)
            .child(stage)
            .child(controls.justify_center().py_2());
        panel.child(div().flex_none().h(px(theme::BUTTON_H_PX))).child(
            div().absolute().size_0().child(
                deferred(anchored().position(Default::default()).snap_to_window().child(overlay))
                    .with_priority(OVERLAY_PRIORITY),
            ),
        )
    }
}
