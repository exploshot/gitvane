use gpui::{App, AsyncApp, ClipboardItem, Global, Task};

use crate::theme;

pub struct CopyNotice {
    pub line: ::texts::Text,
    _expiry: Task<()>,
}

impl Global for CopyNotice {}

pub fn copy_to_clipboard(text: impl Into<String>, line: ::texts::Text, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    let expiry = cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(theme::COPY_NOTICE_DURATION).await;
        cx.update(|cx| {
            cx.remove_global::<CopyNotice>();
            cx.refresh_windows();
        });
    });
    cx.set_global(CopyNotice { line, _expiry: expiry });
    cx.refresh_windows();
}
