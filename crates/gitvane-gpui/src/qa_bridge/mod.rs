#[cfg(not(debug_assertions))]
compile_error!("the qa-bridge feature is development-only and must not be built in release");

pub mod protocol;
mod socket;

use std::path::Path;

use gpui::{
    App, AsyncApp, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, Window, WindowHandle,
};
use serde_json::Value;
use shared_errors::Result;

use crate::model::ShellPage;
use crate::views::AppShell;
use protocol::{Action, Page, Rejection, Request};

#[cfg(target_os = "macos")]
const SCREENSHOT_PROGRAM: &str = "/usr/sbin/screencapture";

impl From<Page> for ShellPage {
    fn from(page: Page) -> Self {
        match page {
            Page::Dashboard => Self::Dashboard,
            Page::PullRequests => Self::PullRequests,
            Page::Workspace => Self::Workspace,
            Page::Agents => Self::Agents,
            Page::Settings => Self::Settings,
        }
    }
}

impl From<ShellPage> for Page {
    fn from(page: ShellPage) -> Self {
        match page {
            ShellPage::Dashboard => Self::Dashboard,
            ShellPage::PullRequests => Self::PullRequests,
            ShellPage::Workspace => Self::Workspace,
            ShellPage::Agents => Self::Agents,
            ShellPage::Settings => Self::Settings,
        }
    }
}

pub const BRIDGE_UNAVAILABLE: &str = "QA bridge did not start";

pub fn start(window: WindowHandle<AppShell>, data_dir: &Path, cx: &mut App) -> Result<()> {
    let mut jobs = socket::serve(data_dir)?;
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(job) = jobs.recv().await {
            let outcome = handle(&window, job.request, cx).await;
            if job.reply.send(outcome).is_err() {
                tracing::debug!("qa bridge client left before the reply");
            }
        }
    })
    .detach();
    Ok(())
}

async fn handle(
    window: &WindowHandle<AppShell>,
    request: Request,
    cx: &mut AsyncApp,
) -> std::result::Result<Value, Rejection> {
    match request {
        Request::State => window
            .update(cx, |shell, window, _| {
                serde_json::to_value(shell.qa_snapshot(window.is_window_active()))
            })
            .map_err(|_| Rejection::WindowGone)?
            .map_err(|_| Rejection::SerializationFailed),
        Request::Act { action } => window
            .update(cx, |shell, window, cx| act(shell, action, window, cx))
            .map_err(|_| Rejection::WindowGone)?,
        Request::Screenshot { path } => {
            let region = window
                .update(cx, |_, window, _| window.bounds())
                .map_err(|_| Rejection::WindowGone)?;
            let region = (
                f32::from(region.origin.x),
                f32::from(region.origin.y),
                f32::from(region.size.width),
                f32::from(region.size.height),
            );
            cx.background_executor().spawn(async move { capture(region, &path) }).await
        }
    }
}

fn act(
    shell: &mut AppShell,
    action: Action,
    window: &mut Window,
    cx: &mut gpui::Context<AppShell>,
) -> std::result::Result<Value, Rejection> {
    match action {
        Action::SelectTab { index } => {
            shell.qa_select_tab(index, cx).then_some(()).ok_or(Rejection::TabOutOfRange)?
        }
        Action::OpenPage { page } => shell.qa_open_page(page.into(), cx),
        Action::Click { element_id } => click(&element_id, window, cx)?,
        Action::TypeText { text } => {
            for character in text.chars() {
                let key = character.to_string();
                let keystroke = Keystroke {
                    modifiers: Modifiers::default(),
                    key: key.clone(),
                    key_char: Some(key),
                };
                window.dispatch_keystroke(keystroke, cx);
            }
        }
        Action::PressKey { key } => {
            let keystroke = Keystroke::parse_with_os(&key, cx.platform_info().os)
                .map_err(|_| Rejection::KeyRejected)?;
            window.dispatch_keystroke(keystroke, cx);
        }
    }
    Ok(Value::Null)
}

fn click(
    element_id: &str,
    window: &mut Window,
    cx: &mut gpui::Context<AppShell>,
) -> std::result::Result<(), Rejection> {
    let bounds = window.debug_bounds(element_id).ok_or(Rejection::ElementNotFound)?;
    let position = bounds.center();
    let modifiers = Modifiers::default();
    let events = [
        PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }),
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
        }),
    ];
    for event in events {
        window.dispatch_event(event, cx);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn capture(
    (x, y, width, height): (f32, f32, f32, f32),
    path: &Path,
) -> std::result::Result<Value, Rejection> {
    let region = format!("{x:.0},{y:.0},{width:.0},{height:.0}");
    let status = shared_types::child_environment::command(SCREENSHOT_PROGRAM)
        .args(["-x", "-R", &region])
        .arg(path)
        .status()
        .map_err(|_| Rejection::ScreenshotFailed)?;
    status
        .success()
        .then(|| serde_json::json!({ "path": path, "region": region }))
        .ok_or(Rejection::ScreenshotFailed)
}

#[cfg(not(target_os = "macos"))]
fn capture(_: (f32, f32, f32, f32), _: &Path) -> std::result::Result<Value, Rejection> {
    Err(Rejection::ScreenshotUnsupported)
}
