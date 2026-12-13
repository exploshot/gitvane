use super::RepositoryView;
use crate::atoms::{muted_text, secondary_button};
use crate::element_ids::{KEY_ESCAPE, KEY_SPACE};
use crate::organisms::FocusTrap;
use crate::runtime::{RepositoryRuntime, jira_media::Media};
use crate::{copy, theme};
use gpui::{
    App, Context, Div, FocusHandle, Image, ImageFormat, KeyDownEvent, ObjectFit, RenderImage, Task,
    Window, anchored, deferred, div, img, prelude::*, px, rgb,
};
use gpui_base::{h_flex, v_flex};
use shared_types::{JiraAttachment, TrackerConnection, TrackerIssuePreview};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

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
        let mut files = v_flex().gap_2();
        for (i, file) in attachments.iter().enumerate() {
            let mut card = v_flex().gap_1().w_full();
            let label = copy::attachment_label(&file.filename, file.size);
            if let Some(connection) = connection {
                if let Some(kind) = Media::classify(&file.filename, file.size) {
                    let auto = kind == Media::Image && automatic > 0;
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
                        kind,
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
                        match providers::jira::attachment_url(&origin, &id) {
                            Ok(url) => cx.open_url(&url),
                            Err(error) => {
                                this.report_read_error(copy::ISSUE_OPEN_FAILED, &error, cx)
                            }
                        }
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
    kind: Media,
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
    pause: watch::Sender<bool>,
    failed: bool,
}

impl Player {
    fn new(source: Preview, window: &Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|player, cx| player.clear(cx)).detach();
        cx.on_release_in(window, |player, window, _| {
            let _ = player.leave_fullscreen(window);
        })
        .detach();
        let mut player = Self {
            fullscreen: None,
            source,
            image: None,
            task: None,
            pause: watch::channel(false).0,
            failed: false,
        };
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
        self.pause.send_replace(false);
        let mut pause = self.pause.subscribe();
        let Preview { runtime, connection, id, kind, .. } = &self.source;
        let (runtime, connection, id, kind) =
            (runtime.clone(), connection.clone(), id.clone(), *kind);
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            let (send, mut frames) = mpsc::channel(1);
            let result = runtime.jira_media(connection, id, kind, send);
            while let Some(frame) = frames.recv().await {
                if pause.wait_for(|paused| !*paused).await.is_err() {
                    return;
                }
                let Some(player) = this.upgrade() else { return };
                player.update(cx, |player, cx| {
                    if let Some(old) = player.image.replace(frame) {
                        cx.drop_image(old, None);
                    }
                    cx.notify();
                });
            }
            let failed = result.await.is_err();
            if let Some(player) = this.upgrade() {
                player.update(cx, |player, cx| {
                    player.failed = failed;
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

    fn toggle_pause(&self) {
        self.pause.send_modify(|paused| *paused = !*paused);
    }

    fn controls(&self, cx: &mut Context<Self>) -> Div {
        let video = self.source.kind == Media::Video;
        let mut panel = h_flex().flex_wrap().gap_2().items_center().flex_none();
        if self.failed {
            panel = panel.child(muted_text(if video {
                copy::MEDIA_VIDEO_ERROR
            } else {
                copy::MEDIA_IMAGE_ERROR
            }));
        }
        if self.task.is_some() {
            if self.image.is_none() {
                panel = panel.child(muted_text(copy::MEDIA_LOADING));
            }
            if video {
                let paused = *self.pause.borrow();
                panel = panel.child(
                    h_flex()
                        .gap_2()
                        .child(secondary_button(
                            "media-pause",
                            if paused { copy::MEDIA_RESUME } else { copy::MEDIA_PAUSE },
                            cx.listener(|player, _, _, cx| {
                                player.toggle_pause();
                                cx.notify();
                            }),
                        ))
                        .child(secondary_button(
                            "media-stop",
                            copy::MEDIA_STOP,
                            cx.listener(|player, _, _, cx| {
                                player.clear(cx);
                                cx.notify();
                            }),
                        )),
                );
            }
        } else if video || self.failed || self.image.is_none() {
            let label = if self.failed {
                copy::RETRY
            } else if video {
                copy::MEDIA_PLAY
            } else {
                copy::MEDIA_SHOW
            };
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
                match event.keystroke.key.as_str() {
                    KEY_ESCAPE => player.close(window, cx),
                    KEY_SPACE if player.source.kind == Media::Video && player.task.is_some() => {
                        player.toggle_pause();
                        cx.notify();
                    }
                    _ => {}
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
