use crate::symbols;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, ClipboardItem, ClipboardString, Global, SharedString,
    Window, div,
};
use team_docs::Zeroizing;

use crate::atoms::{
    ButtonKind, ClickHandler, IconButtonKind, IconName, ScrollRegion, TextInput, button,
    icon_button, mono_text,
};
use crate::copy;
use crate::element_ids::secret_save_button_id;
use crate::molecules::content_layout as layout;
use crate::theme;

#[derive(Default)]
struct ConcealedClipboardGuard {
    hash: Option<u64>,
    quit_hooked: bool,
}

impl Global for ConcealedClipboardGuard {}

fn clear_clipboard_if(cx: &mut App, matches: impl FnOnce(&str) -> bool) -> bool {
    let still_holds =
        cx.read_from_clipboard().and_then(|item| item.text()).is_some_and(|text| matches(&text));
    if still_holds {
        cx.write_to_clipboard(ClipboardItem { entries: Vec::new() });
    }
    still_holds
}

fn clear_clipboard_if_hash_matches(cx: &mut App, hash: u64) -> bool {
    clear_clipboard_if(cx, |current| ClipboardString::text_hash(current) == hash)
}

pub fn forget_copied_secret(value: &str, cx: &mut App) {
    clear_clipboard_if(cx, |current| current.trim() == value.trim());
}

fn copy_concealed(value: &SharedString, cx: &mut App) {
    let text = value.to_string();
    let hash = ClipboardString::text_hash(&text);
    cx.write_to_clipboard(ClipboardItem::new_concealed_string(text));
    let guard = cx.default_global::<ConcealedClipboardGuard>();
    guard.hash = Some(hash);
    let first_use = !std::mem::replace(&mut guard.quit_hooked, true);
    if first_use {
        cx.on_app_quit(|cx| {
            if let Some(hash) = cx.global::<ConcealedClipboardGuard>().hash {
                clear_clipboard_if_hash_matches(cx, hash);
            }
            async {}
        })
        .detach();
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(theme::SECRET_FIELD_CLIPBOARD_CLEAR_DELAY).await;
            if !cx.update(|cx| clear_clipboard_if_hash_matches(cx, hash)) {
                break;
            }
        }
    })
    .detach();
}

#[derive(IntoElement)]
pub struct SecretField {
    id: SharedString,
    value: SharedString,
    save: Option<ClickHandler>,
    input: Option<TextInput>,
}

pub fn secret_field(id: &'static str, value: &Zeroizing<String>) -> SecretField {
    SecretField {
        id: id.into(),
        value: SharedString::from(value.as_str().to_owned()),
        save: None,
        input: None,
    }
}

pub fn secret_input(id: SharedString, value: &str, input: TextInput) -> SecretField {
    SecretField {
        id: format!("{id}-secret").into(),
        value: value.to_owned().into(),
        save: None,
        input: Some(input),
    }
}

impl SecretField {
    pub fn on_save(mut self, save: Option<ClickHandler>) -> Self {
        self.save = save;
        self
    }
}

impl RenderOnce for SecretField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, value, save, input } = self;
        let revealed = window.use_keyed_state(id.clone(), cx, |_, _| false);
        let shown = *revealed.read(cx);
        let toggle_revealed = revealed.clone();
        let toggle = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let next = !*toggle_revealed.read(cx);
            toggle_revealed.write(cx, next);
        };
        let copy_value = value.clone();
        let copy = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            copy_concealed(&copy_value, cx);
        };
        let selector = id.clone();
        let shown_text = match input {
            Some(input) => div().flex_1().min_w_0().child(input.masked(!shown)).into_any_element(),
            None => mono_text(
                if shown { value } else { symbols::SECRET_FIELD_MASK.into() },
                theme::palette().text,
            )
            .debug_selector(move || format!("{selector}-{}", if shown { "value" } else { "mask" }))
            .flex_1()
            .min_w_0()
            .whitespace_nowrap()
            .scroll_x(format!("{id}-scroll"))
            .into_any_element(),
        };
        let actions: Vec<AnyElement> = vec![
            icon_button(
                format!("{id}-reveal"),
                if shown { IconName::EyeOff } else { IconName::Eye },
                if shown { copy::SECRET_FIELD_HIDE } else { copy::SECRET_FIELD_SHOW },
                IconButtonKind::Compact,
                Some(Box::new(toggle)),
            )
            .into_any_element(),
            icon_button(
                format!("{id}-copy"),
                IconName::Copy,
                copy::SECRET_FIELD_COPY,
                IconButtonKind::Compact,
                Some(Box::new(copy)),
            )
            .into_any_element(),
        ];
        let save = save.map(|save| {
            let id = secret_save_button_id(&id);
            button(ButtonKind::Secondary, id, copy::SECRET_FIELD_SAVE, Some(save))
        });
        layout::row(layout::COMPACT)
            .debug_selector(move || id.to_string())
            .child(shown_text)
            .children(actions)
            .children(save)
    }
}
