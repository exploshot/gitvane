use gpui::{
    App, AppContext, Bounds, Context, IntoElement, Render, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use gpui_platform::application;

const WINDOW_TITLE: &str = "GitVane";
const WINDOW_WIDTH_PX: f32 = 1280.0;
const WINDOW_HEIGHT_PX: f32 = 800.0;
const EXIT_WINDOW_FAILURE: i32 = 1;

struct BlankView;

impl Render for BlankView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        match cx.open_window(options, |_, cx| cx.new(|_| BlankView)) {
            Ok(_) => cx.activate(true),
            Err(error) => {
                eprintln!("{WINDOW_TITLE}: window creation failed: {error}");
                std::process::exit(EXIT_WINDOW_FAILURE);
            }
        }
    });
}
