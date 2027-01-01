use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::{MessageCentre, MessageSeverity, ToastAction};
use gitvane_gpui::model::RepositoryTarget;
use gitvane_gpui::runtime::DashboardRuntime;
use gitvane_gpui::views::{AppShell, DashboardView, SettingsView};
use gitvane_gpui::{copy, language};
use gpui::prelude::*;
use gpui::{
    AnyView, Bounds, Context, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId,
    LineLayout, NoopTextSystem, Pixels, PlatformTextSystem, RenderGlyphParams, Size,
    TestAppContext, TestDispatcher, TextRenderingMode, VisualTestContext, Window, div, px,
};
use shared_types::LanguageChoice;
use shared_types::recent_repositories::RecentRepositoryProfile;
use texts::{Label, Language, Part, generate, parse};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const STALE_ALLOWED: [&str; 0] = [];

static LANGUAGE: Mutex<()> = Mutex::new(());

struct Recorder {
    noop: NoopTextSystem,
    drawn: Mutex<BTreeSet<String>>,
}

impl Recorder {
    fn take(&self) -> BTreeSet<String> {
        std::mem::take(&mut *self.drawn.lock().expect("drawn texts"))
    }
}

impl PlatformTextSystem for Recorder {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
        self.noop.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.noop.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> gpui::Result<FontId> {
        self.noop.font_id(descriptor)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.noop.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font: FontId, glyph: GlyphId) -> gpui::Result<Bounds<f32>> {
        self.noop.typographic_bounds(font, glyph)
    }

    fn advance(&self, font: FontId, glyph: GlyphId) -> gpui::Result<Size<f32>> {
        self.noop.advance(font, glyph)
    }

    fn glyph_for_char(&self, font: FontId, ch: char) -> Option<GlyphId> {
        self.noop.glyph_for_char(font, ch)
    }

    fn glyph_raster_bounds(
        &self,
        params: &RenderGlyphParams,
    ) -> gpui::Result<Bounds<DevicePixels>> {
        self.noop.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> gpui::Result<(Size<DevicePixels>, Vec<u8>)> {
        self.noop.rasterize_glyph(params, bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.drawn.lock().expect("drawn texts").insert(text.to_owned());
        self.noop.layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(&self, font: FontId, size: Pixels) -> TextRenderingMode {
        self.noop.recommended_rendering_mode(font, size)
    }
}

struct Mirror(AnyView);

impl Render for Mirror {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn translations() -> (BTreeSet<String>, BTreeSet<String>) {
    let read = |tag: &str| {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales").join(tag);
        let mut source = String::new();
        for entry in std::fs::read_dir(folder).expect("locales") {
            source.push_str(&std::fs::read_to_string(entry.expect("entry").path()).expect("ftl"));
            source.push('\n');
        }
        parse(&source).expect("language files")
    };
    let plain = |message: &[Part]| {
        message
            .iter()
            .map(|part| match part {
                Part::Literal(text) => Some(text.as_str()),
                Part::Variable(_) | Part::Plural { .. } => None,
            })
            .collect::<Option<String>>()
    };
    let german = read("de");
    let pairs: Vec<(String, String)> = read("en")
        .iter()
        .filter_map(|(key, message)| Some((plain(message)?, plain(german.get(key)?)?)))
        .filter(|(english, german)| english != german)
        .collect();
    assert!(!pairs.is_empty());
    let (mut english, german): (BTreeSet<_>, BTreeSet<_>) = pairs.into_iter().unzip();
    let kept: BTreeSet<String> = read("de").values().filter_map(|message| plain(message)).collect();
    english.retain(|text| !kept.contains(text));
    (english, german)
}

fn draw(window: &mut VisualTestContext) {
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
}

struct Titled;

impl Render for Titled {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size(px(100.))
            .debug_selector(|| copy::COMMON_SETTINGS.to_owned())
            .child(copy::COMMON_SETTINGS)
    }
}

fn switch(window: &mut VisualTestContext, choice: LanguageChoice) {
    window.update(|_, cx| {
        language::apply(choice);
        cx.refresh_windows();
    });
    draw(window);
}

#[gpui::test]
fn an_open_window_changes_its_label_and_changes_it_back(cx: &mut TestAppContext) {
    let _language = LANGUAGE.lock().unwrap_or_else(PoisonError::into_inner);
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| Titled);
    let english = copy::COMMON_SETTINGS.english();

    switch(window, LanguageChoice::De);
    let german = copy::COMMON_SETTINGS.as_str();
    assert_ne!(german, english);
    assert!(window.debug_bounds(german).is_some());
    assert!(window.debug_bounds(english).is_none());
    assert_eq!(&*gpui_component::locale(), "de");

    switch(window, LanguageChoice::En);
    assert!(window.debug_bounds(english).is_some());
    assert!(window.debug_bounds(german).is_none());
    assert_eq!(&*gpui_component::locale(), "en");
}

#[gpui::test]
fn a_kept_message_follows_the_switch_and_a_name_stays(cx: &mut TestAppContext) {
    let _language = LANGUAGE.lock().unwrap_or_else(PoisonError::into_inner);
    cx.update(|cx| language::apply(LanguageChoice::De));
    let messages = cx.new(|_| MessageCentre::new());
    let name = copy::FETCH_NOW.english();
    let count: usize = 3;
    let kept = messages.update(cx, |messages, cx| {
        let action = ToastAction::new(copy::FETCH_NOW, |_, _| {});
        let summary = Label::sentence(move || copy::pr_sync_skipped(count));
        messages.push_severity(MessageSeverity::Error, summary, None, Some(action), cx);
        messages.push(name.to_owned(), None, cx);
        let [sentence, branch] = messages.entries() else { panic!("two messages") };
        let button = sentence.action.as_ref().expect("button");
        (sentence.summary.clone(), button.clone(), branch.summary.clone())
    });
    let (summary, button, branch) = kept;
    let german = summary.to_string();

    cx.update(|cx| language::apply(LanguageChoice::En));

    assert_eq!(summary, copy::pr_sync_skipped(count));
    assert_ne!(summary.to_string(), german);
    assert_eq!(button.label(), copy::FETCH_NOW.english());
    assert_eq!(branch, name);
}

#[test]
fn views_mounted_before_a_switch_draw_no_english_text_after_it() {
    let _language = LANGUAGE.lock().unwrap_or_else(PoisonError::into_inner);
    language::apply(LanguageChoice::En);
    let recorder =
        Arc::new(Recorder { noop: NoopTextSystem::new(), drawn: Mutex::new(BTreeSet::new()) });
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, recorder.clone());
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().expect("directory");
    let tokio = tokio::runtime::Runtime::new().expect("tokio");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let session = tokio
        .block_on(async {
            DashboardSession::open(
                Arc::clone(&store),
                RecentRepositoryProfile::Development,
                Arc::new(UnsupportedRemoteReopener),
            )
        })
        .expect("session");
    let runtime = DashboardRuntime::from_session(tokio.handle().clone(), Arc::new(session));
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), std::rc::Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));

    let shell_messages = messages.clone();
    let (shell, window) =
        cx.add_window_view(move |_, cx| AppShell::new(dashboard, shell_messages, cx));
    draw(window);
    let (settings, window) = cx.add_window_view(move |_, cx| {
        SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    draw(window);
    let (english, german) = translations();
    assert!(recorder.take().iter().any(|text| english.contains(text)));

    for view in [AnyView::from(shell.clone()), AnyView::from(settings)] {
        language::apply(LanguageChoice::De);
        shell.update(&mut cx, |shell, cx| shell.rebuild_texts(cx));
        cx.run_until_parked();
        recorder.take();
        let (_, window) = cx.add_window_view(move |_, _| Mirror(view));
        draw(window);
        let drawn = recorder.take();
        assert!(drawn.iter().any(|text| german.contains(text)), "{drawn:?}");
        let stale: Vec<&String> = drawn
            .iter()
            .filter(|text| english.contains(*text) && !STALE_ALLOWED.contains(&text.as_str()))
            .collect();
        assert!(stale.is_empty(), "{stale:?}");
    }
    language::apply(LanguageChoice::En);
    cx.quit();
}

#[test]
fn the_system_language_counts_only_without_a_choice() {
    let system = LanguageChoice::System;
    assert_eq!(language::resolve(system, Some("de-AT")), Language::German);
    assert_eq!(language::resolve(system, Some("fr-FR")), Language::English);
    assert_eq!(language::resolve(system, None), Language::English);
    assert_eq!(language::resolve(LanguageChoice::En, Some("de-DE")), Language::English);
}

#[test]
fn a_missing_translation_shows_english() {
    let code = generate("greeting = Hello", "").expect("english only");
    assert!(code.contains(r#"english: "Hello", german: "Hello""#), "{code}");
}
