use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, Context, Render, Window, div, px};
use shared_errors::{AgentBusRejection, Error};
use store::open_app_sql_store;
use workspace_runtime::data_folder::{DataFolderFault, data_folder_fault, existing_folder};

use super::update_recovery::notice;
use crate::atoms::{ButtonKind, button, muted_text};
use crate::copy;
use crate::element_ids::{DATA_FOLDER_OPEN_ID, DATA_FOLDER_QUIT_ID, DATA_FOLDER_TRY_AGAIN_ID};
use crate::theme;

pub struct DataFolderNotice {
    folder: PathBuf,
    fault: DataFolderFault,
}

impl DataFolderNotice {
    pub fn new(folder: PathBuf, fault: DataFolderFault) -> Self {
        Self { folder, fault }
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = existing_folder(&self.folder) {
            cx.open_with_system(folder);
        }
    }

    fn try_again(&mut self, cx: &mut Context<Self>) {
        match open_app_sql_store(&self.folder) {
            Ok(store) => {
                drop(store);
                cx.restart();
            }
            Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => cx.restart(),
            Err(error) => {
                tracing::warn!(%error, "the data folder still cannot be opened");
                if let Some(fault) = data_folder_fault(&self.folder, &error) {
                    self.fault = fault;
                }
                cx.notify();
            }
        }
    }
}

impl Render for DataFolderNotice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (reason, advice) = copy::data_folder_texts(self.fault);
        let open = button(
            ButtonKind::Secondary,
            DATA_FOLDER_OPEN_ID,
            copy::DATA_FOLDER_OPEN,
            Some(Box::new(cx.listener(|view, _, _, cx| view.open_folder(cx)))),
        );
        let retry = button(
            ButtonKind::Primary,
            DATA_FOLDER_TRY_AGAIN_ID,
            copy::DATA_FOLDER_TRY_AGAIN,
            Some(Box::new(cx.listener(|view, _, _, cx| view.try_again(cx)))),
        );
        let quit = button(
            ButtonKind::Secondary,
            DATA_FOLDER_QUIT_ID,
            copy::UPDATE_QUIT,
            Some(Box::new(cx.listener(|_, _, _, cx| App::quit(cx)))),
        );
        notice(copy::DATA_FOLDER_TITLE.as_str())
            .child(muted_text(reason))
            .child(muted_text(self.folder.display().to_string()))
            .child(muted_text(advice))
            .child(div().flex().gap(px(theme::SPACE_8_PX)).child(retry).child(open).child(quit))
    }
}
