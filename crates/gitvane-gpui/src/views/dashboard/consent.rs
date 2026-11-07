use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AsyncApp, ClickEvent, Context, Entity, EventEmitter, IntoElement, Render, WeakEntity, Window,
    div,
};
use shared_types::remote_consent::RemoteDeploymentConsentRequest;

use crate::copy;
use crate::messages::{MessageCentre, deliver_from_task};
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

impl ConsentDialog {
    pub fn new(
        remote: Arc<RemoteRuntime>,
        messages: Entity<MessageCentre>,
        path: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let preparing = remote.prepare(path.clone());
        let failure_messages = messages.clone();
        let releasing = Arc::clone(&remote);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match preparing.await {
            Ok(request) => match this.upgrade() {
                Some(dialog) => dialog.update(cx, |dialog, cx| {
                    dialog.request = Some(request);
                    cx.notify();
                }),
                None => {
                    if let Err(error) = releasing.decline(request).await {
                        deliver_from_task(
                            &failure_messages,
                            copy::CONSENT_DECLINE_FAILED,
                            Some(error.to_string()),
                            cx,
                        );
                    }
                }
            },
            Err(error) => {
                if let Some(dialog) = this.upgrade() {
                    deliver_from_task(
                        &failure_messages,
                        copy::CONSENT_PREPARE_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                    dialog.update(cx, |_, cx| cx.emit(ConsentOutcome::Closed));
                }
            }
        })
        .detach();
        Self { remote, messages, path, request: None, deciding: false }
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
                    deliver_from_task(
                        &messages,
                        copy::CONSENT_APPROVE_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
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
        if self.deciding {
            return;
        }
        let Some(request) = self.request.clone() else {
            cx.emit(ConsentOutcome::Closed);
            return;
        };
        self.deciding = true;
        cx.notify();
        let declining = self.remote.decline(request);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = declining.await {
                deliver_from_task(
                    &messages,
                    copy::CONSENT_DECLINE_FAILED,
                    Some(error.to_string()),
                    cx,
                );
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
