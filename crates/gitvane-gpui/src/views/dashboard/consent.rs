use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AsyncApp, ClickEvent, Context, Entity, EventEmitter, IntoElement, Render, WeakEntity, Window,
    div,
};
use shared_errors::Error;
use shared_types::remote_consent::RemoteDeploymentConsentRequest;

use crate::copy;
use crate::messages::MessageCentre;
use crate::organisms::consent_dialog;
use crate::remote::RemoteRuntime;

pub enum ConsentOutcome {
    Approved(String),
    Closed,
}

pub struct ConsentDialog {
    remote: Arc<RemoteRuntime>,
    messages: Entity<MessageCentre>,
    path: String,
    request: Option<RemoteDeploymentConsentRequest>,
    deciding: bool,
}

impl EventEmitter<ConsentOutcome> for ConsentDialog {}

fn report(
    messages: &Entity<MessageCentre>,
    summary: &'static str,
    error: &Error,
    cx: &mut AsyncApp,
) {
    messages.update(cx, |messages, cx| messages.push(summary, Some(error.to_string()), cx));
}

impl ConsentDialog {
    pub fn new(
        remote: Arc<RemoteRuntime>,
        messages: Entity<MessageCentre>,
        path: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let preparing = remote.prepare(path.clone());
        let failure_messages = messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match preparing.await {
            Ok(request) => {
                if let Some(dialog) = this.upgrade() {
                    dialog.update(cx, |dialog, cx| {
                        dialog.request = Some(request);
                        cx.notify();
                    });
                }
            }
            Err(error) => {
                report(&failure_messages, copy::CONSENT_PREPARE_FAILED, &error, cx);
                if let Some(dialog) = this.upgrade() {
                    dialog.update(cx, |_, cx| cx.emit(ConsentOutcome::Closed));
                }
            }
        })
        .detach();
        Self { remote, messages, path, request: None, deciding: false }
    }

    pub fn is_deciding(&self) -> bool {
        self.deciding
    }

    pub fn request(&self) -> Option<&RemoteDeploymentConsentRequest> {
        self.request.as_ref()
    }

    pub fn approve(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.request.clone() else {
            return;
        };
        if self.deciding {
            return;
        }
        self.deciding = true;
        cx.notify();
        let approving = self.remote.approve(request);
        let messages = self.messages.clone();
        let path = self.path.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match approving.await {
                Ok(()) => ConsentOutcome::Approved(path),
                Err(error) => {
                    report(&messages, copy::CONSENT_APPROVE_FAILED, &error, cx);
                    ConsentOutcome::Closed
                }
            };
            if let Some(dialog) = this.upgrade() {
                dialog.update(cx, |_, cx| cx.emit(outcome));
            }
        })
        .detach();
    }

    pub fn decline(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.request.clone() else {
            return;
        };
        if self.deciding {
            return;
        }
        self.deciding = true;
        cx.notify();
        let declining = self.remote.decline(request);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = declining.await {
                report(&messages, copy::CONSENT_DECLINE_FAILED, &error, cx);
            }
            if let Some(dialog) = this.upgrade() {
                dialog.update(cx, |_, cx| cx.emit(ConsentOutcome::Closed));
            }
        })
        .detach();
    }
}

impl Render for ConsentDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().child(consent_dialog(
            self.request.as_ref(),
            self.deciding,
            Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.approve(cx))),
            Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.decline(cx))),
        ))
    }
}
