use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_gpui::atoms::{gutter_background, line_background, line_bar, line_foreground};
use gitvane_gpui::element_ids::{
    DIFF_GUTTER_SELECTOR, DIFF_HUNK_SELECTOR, DIFF_MARKER_SELECTOR, DIFF_PINNED_SELECTOR,
    diff_line_selector,
};
use gitvane_gpui::model::{
    Anchoring, DiffEffect, DiffLayout, DiffModel, DiffRow, LineAnchor, SourceSyntax, SyntaxFailure,
    SyntaxKind, SyntaxLanguage, TextRun, TokenCache, changed_word_ranges, flatten, syntax_emphases,
    syntax_language, take_syntax_failures, text_runs, word_emphasis,
};
use gitvane_gpui::molecules::GapAction;
use gitvane_gpui::organisms::{
    CloseAction, DiffViewer, FocusAction, HunkStepAction, LayoutAction, LineAction, diff_viewer,
};
use gitvane_gpui::theme;
use gpui::{
    Context, Entity, FocusHandle, IntoElement, KeyUpEvent, Keystroke, ParentElement, Render,
    ScrollHandle, Styled, TestAppContext, VisualTestContext, Window, div, point, px, rgb,
    transparent_black,
};
use shared_types::{
    DiffBlob, DiffContext, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin,
    DiffTarget, HunkLineSelection, HunkSelection,
};

use crate::support;

const VIEWPORT_PX: f32 = 400.0;
const BODY_LINES: usize = 40;
const GUTTERS_PER_LINE: f32 = 2.0;
const PINNED_SCROLL_ROWS: f32 = 5.0;
const LONG_LINE_BYTES: usize = 5000;
const EXTENSION_CASES: [(&str, Option<SyntaxLanguage>); 32] = [
    ("src/a.rs", Some("rust")),
    ("a.ts", Some("typescript")),
    ("a.tsx", Some("tsx")),
    ("a.mjs", Some("javascript")),
    ("a.cjs", Some("javascript")),
    ("a.js", Some("javascript")),
    ("a.JSON", Some("json")),
    ("Cargo.toml", Some("toml")),
    ("ci.yaml", Some("yaml")),
    ("ci.yml", Some("yaml")),
    ("src/Program.cs", Some("csharp")),
    ("README.md", Some("markdown")),
    ("a.py", Some("python")),
    ("run.sh", Some("bash")),
    ("a.css", Some("css")),
    ("a.html", Some("html")),
    ("main.go", Some("go")),
    ("a.h", Some("c")),
    ("a.cpp", Some("cpp")),
    ("Makefile", Some("make")),
    ("GNUmakefile", Some("make")),
    ("build/Makefile.am", Some("make")),
    ("build/Makefile.in", Some("make")),
    ("rules.mk", Some("make")),
    ("ts", None),
    ("dir/rs", None),
    ("notes.txt", None),
    ("dir.rs/readme", None),
    ("archive.tar.gz", None),
    ("", None),
    ("a.unknownext", None),
    ("a.", None),
];

fn text_line(origin: DiffLineOrigin, number: u32, text: &str) -> DiffLine {
    DiffLine {
        origin,
        old_lineno: Some(number),
        new_lineno: Some(number),
        content: format!("{text}\n"),
        raw_content: Vec::new(),
    }
}

fn hunk(selectable: bool, lines: Vec<DiffLine>) -> DiffHunk {
    DiffHunk {
        selection: selectable
            .then(|| HunkSelection { id: "hunk".to_owned(), lines: HunkLineSelection::WholeHunk }),
        header: "@@ -1,4 +1,4 @@".to_owned(),
        old_start: 1,
        old_lines: 4,
        new_start: 1,
        new_lines: 4,
        lines,
    }
}

fn file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks,
    }
}

fn body(selectable: bool) -> DiffHunk {
    let lines = (0..BODY_LINES as u32)
        .map(|number| text_line(DiffLineOrigin::Addition, number, "let value = 1;"))
        .collect();
    hunk(selectable, lines)
}

fn two_hunks() -> Vec<DiffFile> {
    vec![file("a.rs", vec![body(true), body(true)])]
}

fn ready(files: Vec<DiffFile>) -> DiffModel {
    let mut model = DiffModel::default();
    let generation = model.begin("abc1234");
    model.apply(generation, Ok(files));
    model
}

fn kinds(text: &str, language: SyntaxLanguage) -> Vec<(SyntaxKind, String)> {
    let lines = [text_line(DiffLineOrigin::Context, 1, text)];
    let emphasis = syntax_emphases(Some(language), &lines, |line| {
        Cow::Borrowed(line.content.trim_end_matches(['\r', '\n']))
    });
    emphasis[0]
        .syntax()
        .iter()
        .map(|entry| (entry.kind, text[entry.range.clone()].to_owned()))
        .collect()
}

#[test]
fn the_language_follows_the_file_extension() {
    let mut matched = 0;
    for (path, expected) in EXTENSION_CASES {
        assert_eq!(syntax_language(path), expected, "{path}");
        matched += usize::from(expected.is_some());
    }
    assert_eq!(matched, EXTENSION_CASES.iter().filter(|(_, language)| language.is_some()).count());
    assert!(matched >= 9);
}

#[test]
fn rust_tokens_cover_keywords_numbers_and_trailing_comments() {
    let found = kinds("let x = 42u8; // done", "rust");
    assert!(found.contains(&(SyntaxKind::Keyword, "let".to_owned())), "{found:?}");
    assert!(found.contains(&(SyntaxKind::Number, "42u8".to_owned())), "{found:?}");
    assert!(found.contains(&(SyntaxKind::Comment, "// done".to_owned())), "{found:?}");
}

#[test]
fn csharp_diff_lines_highlight_keywords_numbers_strings_and_comments() {
    let found = kinds(r#"public static int Count = 42; // "total""#, "csharp");
    assert!(found.contains(&(SyntaxKind::Keyword, "public".to_owned())), "{found:?}");
    assert!(found.contains(&(SyntaxKind::Number, "42".to_owned())), "{found:?}");
    assert!(found.iter().any(|(kind, _)| *kind == SyntaxKind::Comment), "{found:?}");
}

#[test]
fn csharp_and_typescript_color_types_functions_strings_and_comments() {
    let cases = [
        ("csharp", "class Box { public List<string> Run() { return Load(\"a\"); } } // done"),
        ("typescript", "const items: Map<string, number> = load('a'); // done"),
    ];
    let mut populated = 0;
    for (language, text) in cases {
        let found = kinds(text, language);
        for kind in [
            SyntaxKind::Keyword,
            SyntaxKind::Type,
            SyntaxKind::Function,
            SyntaxKind::String,
            SyntaxKind::Comment,
        ] {
            assert!(
                found.iter().any(|(found_kind, _)| *found_kind == kind),
                "{language} {kind:?} {found:?}"
            );
            for dark in [true, false] {
                let palette = theme::palette_of(dark);
                let color = theme::syntax_color(dark, Some(language), kind);
                for background in [
                    palette.text,
                    palette.diff_addition_word_bg.bits(),
                    palette.diff_deletion_word_bg.bits(),
                ] {
                    assert_ne!(color, background, "{language} {kind:?} dark={dark}");
                }
                populated += 1;
            }
        }
    }
    assert!(populated >= 20);
    for dark in [true, false] {
        assert_ne!(
            theme::syntax_color(dark, Some("csharp"), SyntaxKind::Attribute),
            theme::syntax_color(dark, Some("typescript"), SyntaxKind::Attribute),
        );
    }
}

#[test]
fn typescript_tsx_and_markdown_highlight_through_tree_sitter() {
    let typescript = kinds("const ratio: number = total / count;", "typescript");
    assert!(typescript.contains(&(SyntaxKind::Keyword, "const".to_owned())), "{typescript:?}");
    let tsx = kinds("const a = <b>{1}</b>; // x", "tsx");
    assert!(tsx.iter().any(|(kind, _)| *kind == SyntaxKind::Comment), "{tsx:?}");
    let markdown = kinds("# Heading", "markdown");
    assert!(markdown.iter().any(|(kind, _)| *kind == SyntaxKind::Keyword), "{markdown:?}");
}

#[test]
fn a_multiline_string_highlights_across_the_lines_of_one_side() {
    let lines = [
        text_line(DiffLineOrigin::Context, 1, "let s = \"a"),
        text_line(DiffLineOrigin::Context, 2, "b\";"),
    ];
    let emphasis = syntax_emphases(Some("rust"), &lines, |line| {
        Cow::Borrowed(line.content.trim_end_matches(['\r', '\n']))
    });
    assert!(emphasis[1].syntax().iter().any(|entry| entry.kind == SyntaxKind::String));
}

#[test]
fn an_oversized_line_gets_no_word_ranges() {
    let long = "a".repeat(LONG_LINE_BYTES);
    assert_eq!(changed_word_ranges(&long, "b"), (None, None));
}

#[test]
fn changed_words_span_the_differing_middle() {
    let (before, after) = changed_word_ranges("let a = 1;", "let b = 1;");
    assert_eq!(before, Some(4..5));
    assert_eq!(after, Some(4..5));
    assert_eq!(changed_word_ranges("same", "same"), (None, None));
    let (before, after) = changed_word_ranges("x", "x + y");
    assert_eq!(before, None);
    assert_eq!(after, Some(1..5));
}

#[test]
fn replacements_pair_by_position_inside_a_hunk() {
    let lines = vec![
        text_line(DiffLineOrigin::Context, 1, "keep"),
        text_line(DiffLineOrigin::Deletion, 2, "let a = 1;"),
        text_line(DiffLineOrigin::Deletion, 3, "gone"),
        text_line(DiffLineOrigin::Addition, 2, "let b = 1;"),
        text_line(DiffLineOrigin::Context, 4, "keep"),
    ];
    let emphasis = word_emphasis(&hunk(false, lines));
    assert_eq!(emphasis, vec![None, Some(4..5), None, Some(4..5), None]);
}

#[test]
fn runs_tile_the_text_and_carry_syntax_and_change() {
    let lines = [text_line(DiffLineOrigin::Context, 1, "let a = 1;")];
    let emphasis = syntax_emphases(Some("rust"), &lines, |line| {
        Cow::Borrowed(line.content.trim_end_matches(['\r', '\n']))
    })
    .remove(0)
    .with_changed(Some(4..5));
    let runs = text_runs("let a = 1;", &emphasis);
    assert!(runs.len() >= 4, "{runs:?}");
    assert_eq!(runs.first().map(|run| run.range.start), Some(0));
    assert_eq!(runs.last().map(|run| run.range.end), Some(10));
    assert!(runs.windows(2).all(|pair| pair[0].range.end == pair[1].range.start));
    let keyword = |run: &&TextRun| run.syntax == Some(SyntaxKind::Keyword);
    assert_eq!(runs.iter().filter(keyword).count(), 1);
    assert_eq!(runs.iter().filter(|run| run.changed).count(), 1);
    assert_eq!(text_runs("", &emphasis), Vec::new());
}

#[test]
fn flattened_lines_carry_the_file_language_and_changed_range() {
    let lines = vec![
        text_line(DiffLineOrigin::Deletion, 1, "let a = 1;"),
        text_line(DiffLineOrigin::Addition, 1, "let b = 1;"),
    ];
    let files = vec![Arc::new(file("a.rs", vec![hunk(false, lines)]))];
    for layout in [DiffLayout::Unified, DiffLayout::Split] {
        let views: Vec<_> = flatten(
            &files,
            &[],
            layout,
            Anchoring::Staging,
            &mut TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
        )
        .into_iter()
        .flat_map(|row| match row {
            DiffRow::Unified(view) => vec![view],
            DiffRow::Split { old, new } => old.into_iter().chain(new).collect(),
            _ => Vec::new(),
        })
        .collect();
        assert_eq!(views.len(), 2);
        for view in views {
            assert!(!view.emphasis.syntax().is_empty());
            assert_eq!(view.emphasis.changed, Some(4..5));
        }
    }
}

#[test]
fn a_typescript_diff_line_with_a_division_still_highlights() {
    let text = "const ratio: number = total / count;";
    let lines = vec![text_line(DiffLineOrigin::Addition, 1, text)];
    let files = vec![Arc::new(file("src/a.ts", vec![hunk(false, lines)]))];
    let rows = flatten(
        &files,
        &[],
        DiffLayout::Unified,
        Anchoring::Staging,
        &mut TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
    );
    let highlighted: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            DiffRow::Unified(view) => Some(view.emphasis.syntax().len()),
            _ => None,
        })
        .collect();
    assert_eq!(highlighted.len(), 1);
    assert!(highlighted.iter().all(|count| *count > 0));
}

#[test]
fn the_pinned_header_needs_two_hunks_and_a_body_row_on_top() {
    let two = ready(two_hunks());
    assert!(two.pinned_header(0).is_none(), "file row");
    assert!(two.pinned_header(1).is_none(), "hunk row");
    let pinned: Vec<_> = (0..two.len()).filter(|top| two.pinned_header(*top).is_some()).collect();
    assert_eq!(pinned.len(), 2 * BODY_LINES);
    assert!(pinned.iter().all(|top| *top > 1));
    assert!(two.pinned_header(two.len()).is_none());
    let one = ready(vec![file("a.rs", vec![body(true)])]);
    assert!((0..one.len()).all(|top| one.pinned_header(top).is_none()));
    assert!(one.len() > BODY_LINES);
}

struct DiffHost {
    model: DiffModel,
    scroll: ScrollHandle,
    focus: FocusAction,
    close: CloseAction,
    close_focus: FocusHandle,
    line: LineAction,
    context: GapAction,
}

impl Render for DiffHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let hunk_step: HunkStepAction = Rc::new(|_, _| {});
        let props = DiffViewer {
            relation: None,
            model: &self.model,
            scroll: &self.scroll,
            hunk_action: None,
            line_action: Some(&self.line),
            range_action: None,
            composer: None,
            focused: false,
            on_focus: &self.focus,
            on_close: &self.close,
            close_focus: &self.close_focus,
            on_edit: None,
            tools: None,
            blame: None,
            on_context: &self.context,
            on_less_all: &self.focus,
            on_hunk_step: &hunk_step,
            on_wrap: &self.focus,
            dependencies: None,
            agent_markers: None,
            on_thread: None,
            tickets: None,
            review_mark: None,
        };
        let layout: LayoutAction = Rc::new(|_, _| {});
        div().h(px(VIEWPORT_PX)).flex().flex_col().child(diff_viewer(&props, &layout))
    }
}

fn mount(cx: &mut TestAppContext, scrolled_rows: f32) -> &mut VisualTestContext {
    mount_closing(cx, scrolled_rows, Rc::new(|_, _| {})).1
}

fn mount_closing(
    cx: &mut TestAppContext,
    scrolled_rows: f32,
    close: CloseAction,
) -> (Entity<DiffHost>, &mut VisualTestContext) {
    let scroll = ScrollHandle::new();
    scroll.set_offset(point(px(0.0), px(-scrolled_rows * theme::ROW_H_DENSE_PX)));
    let (host, window) = cx.add_window_view(move |_, cx| {
        let close_focus = cx.focus_handle().tab_stop(true);
        DiffHost {
            model: ready(two_hunks()),
            scroll,
            focus: Rc::new(|_| {}),
            close,
            close_focus,
            line: Rc::new(|_, _| {}),
            context: Rc::new(|_, _, _, _| {}),
        }
    });
    support::redraw(window);
    (host, window)
}

fn first_line() -> String {
    diff_line_selector(LineAnchor { file: 0, hunk: 0, index: 0 })
}

#[test]
fn diff_rows_mount_at_the_vue_row_height() {
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx, 0.0);
    let found = support::bounds(window, first_line());
    assert!(found.is_some(), "first diff line not mounted");
    if let Some(found) = found {
        assert_eq!(f32::from(found.size.height), theme::ROW_H_DENSE_PX);
    }
}

#[test]
fn a_scrolled_diff_pins_the_hunk_header_and_a_top_diff_does_not() {
    let mut cx = TestAppContext::single();
    let top = mount(&mut cx, 0.0);
    assert!(support::bounds(top, DIFF_PINNED_SELECTOR.to_owned()).is_none());
    let mut cx = TestAppContext::single();
    let scrolled = mount(&mut cx, PINNED_SCROLL_ROWS);
    let pinned = support::bounds(scrolled, DIFF_PINNED_SELECTOR.to_owned());
    assert!(pinned.is_some(), "pinned header missing");
    if let Some(pinned) = pinned {
        assert_eq!(f32::from(pinned.size.height), theme::ROW_H_DENSE_PX);
    }
}

#[test]
fn line_tones_follow_the_origin_and_selection() {
    let palette = theme::palette();
    let origins = [Some(DiffLineOrigin::Addition), Some(DiffLineOrigin::Deletion)];
    let backgrounds: Vec<u32> = origins.iter().map(|origin| line_background(*origin)).collect();
    assert_eq!(
        backgrounds,
        vec![
            theme::composite(palette.diff_surface, palette.diff_addition_bg),
            theme::composite(palette.diff_surface, palette.diff_deletion_bg),
        ]
    );
    assert_eq!(line_background(Some(DiffLineOrigin::Context)), palette.diff_surface);
    assert_eq!(line_background(None), palette.diff_surface);
    assert_eq!(line_foreground(origins[0]), palette.diff_addition_text);
    assert_eq!(line_foreground(origins[1]), palette.diff_deletion_text);
    assert_eq!(line_foreground(None), palette.text);
    assert_eq!(line_bar(origins[0], false), rgb(palette.diff_addition_text).into());
    assert_eq!(line_bar(origins[1], false), rgb(palette.diff_deletion_text).into());
    assert_eq!(line_bar(None, false), transparent_black());
    assert_eq!(line_bar(origins[0], true), rgb(palette.accent).into());
    assert_eq!(line_bar(None, true), rgb(palette.accent).into());
}

#[test]
fn gutters_are_darker_than_the_surface_and_take_the_change_tint() {
    let palette = theme::palette();
    let addition = gutter_background(Some(DiffLineOrigin::Addition));
    let deletion = gutter_background(Some(DiffLineOrigin::Deletion));
    let plain = [Some(DiffLineOrigin::Context), None].map(gutter_background);
    assert_eq!(plain, [palette.diff_gutter; 2]);
    assert_eq!(addition, theme::composite(palette.diff_gutter, palette.diff_gutter_addition_bg));
    assert_eq!(deletion, theme::composite(palette.diff_gutter, palette.diff_gutter_deletion_bg));
    assert_ne!(addition, deletion);
    assert_ne!(addition, palette.diff_gutter);
    assert_ne!(deletion, palette.diff_gutter);
    assert_ne!(palette.diff_gutter, palette.diff_surface);
}

#[test]
fn line_cells_mount_with_the_vue_bar_gutter_and_marker_widths() {
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx, 0.0);
    let line = support::bounds(window, first_line());
    let gutter = support::bounds(window, DIFF_GUTTER_SELECTOR.to_owned());
    let marker = support::bounds(window, DIFF_MARKER_SELECTOR.to_owned());
    let cells = [line, gutter, marker];
    assert_eq!(cells.iter().flatten().count(), cells.len());
    if let [Some(line), Some(gutter), Some(marker)] = cells {
        let leading = theme::DIFF_BAR_WIDTH_PX + GUTTERS_PER_LINE * theme::DIFF_GUTTER_WIDTH_PX;
        assert_eq!(f32::from(marker.origin.x - line.origin.x), leading);
        assert_eq!(f32::from(gutter.size.width), theme::DIFF_GUTTER_WIDTH_PX);
        assert_eq!(f32::from(marker.size.width), theme::DIFF_MARKER_WIDTH_PX);
    }
}

#[test]
fn hunk_header_rows_mount_at_the_vue_row_height() {
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx, 0.0);
    let found = support::bounds(window, DIFF_HUNK_SELECTOR.to_owned());
    assert!(found.is_some(), "hunk header row not mounted");
    if let Some(found) = found {
        assert_eq!(f32::from(found.size.height), theme::ROW_H_DENSE_PX);
    }
}

#[test]
fn the_close_control_is_a_tab_stop_that_the_enter_key_activates() {
    let closes = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&closes);
    let mut cx = TestAppContext::single();
    let (host, window) =
        mount_closing(&mut cx, 0.0, Rc::new(move |_, _| counter.set(counter.get() + 1)));
    let close_focus = host.read_with(&*window, |host, _| host.close_focus.clone());
    assert!(close_focus.tab_stop);
    window.update(|window, cx| window.focus(&close_focus, cx));
    support::redraw(window);
    window.simulate_keystrokes("enter");
    window.simulate_event(KeyUpEvent { keystroke: Keystroke::parse("enter").expect("keystroke") });
    assert_eq!(closes.get(), 1);
}

#[test]
fn flattened_csharp_lines_color_every_scope_and_an_unknown_grammar_is_reported() {
    let text = "[Obsolete] public decimal Total() => order.Amount + 1; // sum";
    let lines = vec![text_line(DiffLineOrigin::Addition, 1, text)];
    let files = vec![Arc::new(file("src/Order.cs", vec![hunk(false, lines)]))];
    let rows = flatten(
        &files,
        &[],
        DiffLayout::Unified,
        Anchoring::Staging,
        &mut TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
    );
    let colored: Vec<SyntaxKind> = rows
        .iter()
        .filter_map(|row| match row {
            DiffRow::Unified(view) => Some(text_runs(text, &view.emphasis).into_owned()),
            _ => None,
        })
        .flatten()
        .filter_map(|run| run.syntax)
        .collect();
    for kind in [SyntaxKind::Keyword, SyntaxKind::Number, SyntaxKind::Comment] {
        assert!(colored.contains(&kind), "{kind:?} missing from {colored:?}");
    }
    assert!(take_syntax_failures().is_empty());
    syntax_emphases(Some("klingon"), &[text_line(DiffLineOrigin::Context, 1, text)], |line| {
        Cow::Borrowed(line.content.as_str())
    });
    assert_eq!(take_syntax_failures(), vec![SyntaxFailure::UnresolvedLanguage("klingon")]);
}

#[test]
fn jsx_tags_attributes_and_fragments_are_colored() {
    let cases = ["tsx", "javascript"];
    let mut populated = 0;
    for language in cases {
        let found = kinds(r#"const a = <><div className="x"><Box /></div></>;"#, language);
        for expected in [
            (SyntaxKind::Tag, "<>"),
            (SyntaxKind::Tag, "div"),
            (SyntaxKind::Tag, "Box"),
            (SyntaxKind::Attribute, "className"),
        ] {
            assert!(
                found.contains(&(expected.0, expected.1.to_owned())),
                "{language} {expected:?} {found:?}"
            );
            populated += 1;
        }
    }
    assert!(populated >= 8);
}

#[test]
fn a_hunk_inside_a_template_literal_is_colored_from_the_full_file() {
    const SOURCE: &str = "const q = `\nfrom\n`;\nconst done = true;\nconst r = `\n`;\n";
    let lines = vec![
        text_line(DiffLineOrigin::Context, 3, "`;"),
        text_line(DiffLineOrigin::Context, 4, "const done = true;"),
        text_line(DiffLineOrigin::Context, 5, "const r = `"),
    ];
    let mut changed = file("src/a.ts", vec![hunk(false, lines)]);
    let blob = |oid: &str| Some(DiffBlob { oid: Some(oid.to_owned()), bytes: SOURCE.len() as u64 });
    changed.old_blob = blob("old");
    changed.new_blob = blob("new");
    changed.context = Some(DiffContext {
        id: "context".to_owned(),
        target: DiffTarget::IndexToHead,
        old_path_bytes: None,
        new_path_bytes: None,
        old_line_count: 6,
        new_line_count: 6,
    });
    let mut model = DiffModel::default();
    let generation = model.begin("src/a.ts");
    model.apply(generation, Ok(vec![changed]));
    let keyword_on_code = |model: &DiffModel| {
        model.visible(0..model.len()).iter().any(|row| {
            matches!(row, DiffRow::Unified(view) if view.new_lineno == Some(4)
                && view.emphasis.syntax().iter().any(|entry| entry.kind == SyntaxKind::Keyword))
        })
    };
    assert!(!keyword_on_code(&model));

    let parsed: Vec<_> = model
        .source_requests()
        .into_iter()
        .map(|request| (request.key, Ok(SourceSyntax::parse(request.language, SOURCE))))
        .collect();
    assert_eq!(parsed.len(), 2);
    assert_eq!(model.apply_sources(Ok(parsed)), DiffEffect::Applied);

    assert!(keyword_on_code(&model));
    assert!(model.source_requests().is_empty());
}
