macro_rules! forward {
    ($entity:expr; ($($arg:ident: $ty:ty),*) => $event:expr) => {{
        let entity = $entity.clone();
        ::std::rc::Rc::new(move |$($arg: $ty,)* cx: &mut ::gpui::App| entity.update(cx, |_, cx| cx.emit($event)))
    }};
}
