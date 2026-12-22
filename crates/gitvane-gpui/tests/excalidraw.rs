use std::sync::Arc;

use gitvane_gpui::model::{
    DrawingError, ImageDimensions, ImagePreview, drawing_preview, excalidraw_drawing,
};
use gitvane_gpui::theme;
use gpui::SvgRenderer;
use serde_json::{Value, json};

const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn element(kind: &str, extra: Value) -> Value {
    let mut base = json!({
        "type": kind, "x": 10, "y": 20, "width": 100, "height": 50, "angle": 0,
        "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 2,
        "strokeStyle": "solid", "opacity": 100, "roundness": null, "isDeleted": false
    });
    let fields = base.as_object_mut().expect("element object");
    fields.extend(extra.as_object().expect("extra object").clone());
    base
}

fn scene(elements: Vec<Value>) -> Vec<u8> {
    let files = json!({
        "pixel": { "dataURL": format!("data:image/png;base64,{PIXEL}") },
        "remote": { "dataURL": "https://example.test/picture.png" },
        "vector": { "dataURL": "data:image/svg+xml;base64,PHN2Zy8+" }
    });
    let scene = json!({ "type": "excalidraw", "elements": elements, "appState": {
        "viewBackgroundColor": "#fafafa" }, "files": files });
    serde_json::to_vec(&scene).expect("scene")
}

#[test]
fn every_supported_element_becomes_one_picture_the_renderer_accepts() {
    let line = json!({ "points": [[0, 0], [40, 30], [100, 50]], "endArrowhead": "arrow",
        "roundness": { "type": 2 }, "strokeStyle": "dashed" });
    let source = scene(vec![
        element("rectangle", json!({ "angle": 0.5, "backgroundColor": "#ffc9c9" })),
        element("ellipse", json!({})),
        element("diamond", json!({})),
        element("arrow", line.clone()),
        element("line", line.clone()),
        element("freedraw", line),
        element(
            "text",
            json!({ "text": "a < b & c\n\u{1}</svg>", "fontSize": 20,
            "fontFamily": 5, "textAlign": "center", "lineHeight": 1.25 }),
        ),
        element("image", json!({ "fileId": "pixel" })),
        element("frame", json!({ "name": "Frame" })),
        element("embeddable", json!({ "isDeleted": true })),
    ]);
    let ImagePreview::Ready(ready) = drawing_preview(&source) else {
        panic!("the drawing must render");
    };
    assert_eq!(ready.undrawn, 0);
    assert_eq!(ready.bytes, source.len() as u64);
    assert!(ready.dimensions.width > 100 && ready.dimensions.height > 50);
    ImageDimensions::measure(&ready.image, SvgRenderer::new(Arc::new(())))
        .expect("the renderer reads the generated picture");
}

#[test]
fn untrusted_elements_are_counted_and_never_reach_the_picture() {
    let drawing = excalidraw_drawing(&scene(vec![
        element("rectangle", json!({})),
        element("embeddable", json!({ "link": "https://example.test" })),
        element("image", json!({ "fileId": "remote" })),
        element("image", json!({ "fileId": "vector" })),
        element("image", json!({ "fileId": "missing" })),
        element("ellipse", json!({ "x": 1e12 })),
        element("ellipse", json!({ "strokeColor": "url(#a)\"/><image href=\"file:///etc/passwd" })),
        json!("not an element"),
    ]))
    .expect("the rest of the drawing renders");
    assert_eq!(drawing.undrawn, 7);
    assert!(!drawing.svg.contains("href") && !drawing.svg.contains("url("));
}

#[test]
fn oversized_empty_and_foreign_files_are_refused() {
    let many = vec![element("rectangle", json!({})); theme::EXCALIDRAW_MAX_ELEMENTS + 1];
    let points = vec![[0, 0]; theme::EXCALIDRAW_MAX_POINTS + 1];
    let refused = |source: &[u8]| excalidraw_drawing(source).expect_err("refused");
    assert_eq!(refused(&scene(many)), DrawingError::TooLarge);
    let path = element("freedraw", json!({ "points": points }));
    assert_eq!(refused(&scene(vec![path])), DrawingError::TooLarge);
    let huge = json!({ "backgroundColor": "#ffffff", "width": 9_000, "height": 9_000 });
    assert_eq!(refused(&scene(vec![element("ellipse", huge); 200])), DrawingError::TooLarge);
    assert_eq!(refused(&scene(Vec::new())), DrawingError::Empty);
    assert_eq!(refused(b"{\"elements\": 3}"), DrawingError::Malformed);
}
