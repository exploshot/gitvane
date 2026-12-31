use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::Image;
use image::{ImageFormat, ImageReader};
use serde::Deserialize;
use serde_json::Value;

use crate::model::{ImageDimensions, ImageNotice, ImagePreview, ReadyImage};
use crate::theme;

const PAPER: &str = "#ffffff";
const NO_PAINT: &str = "none";
const TRANSPARENT: &str = "transparent";
const NAMED_COLORS: [&str; 16] = [
    "aqua", "black", "blue", "fuchsia", "gray", "green", "lime", "maroon", "navy", "olive",
    "purple", "red", "silver", "teal", "white", "yellow",
];
const HEX_MARK: char = '#';
const HEX_LENGTHS: [usize; 4] = [3, 4, 6, 8];
const DELETED_FIELD: &str = "isDeleted";
const DATA_SCHEME: &str = "data:";
const BASE64_MARK: &str = ";base64,";
const MONOSPACE_FONTS: [u32; 2] = [3, 8];
const CUBIC_TENSION: f64 = 6.0;
const FULL_OPACITY: f64 = 100.0;

type Point = [f64; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawingError {
    Malformed,
    TooLarge,
    Empty,
}

#[derive(Debug, Clone)]
pub struct Drawing {
    pub svg: String,
    pub dimensions: ImageDimensions,
    pub undrawn: usize,
    pub view: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scene {
    elements: Vec<Value>,
    app_state: Option<AppState>,
    #[serde(default)]
    files: HashMap<String, SceneFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppState {
    view_background_color: Option<String>,
}

#[derive(Deserialize)]
struct SceneFile {
    #[serde(rename = "dataURL")]
    data_url: String,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Rectangle,
    Ellipse,
    Diamond,
    Arrow,
    Line,
    Freedraw,
    Text,
    Image,
    Frame,
    Magicframe,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum StrokeStyle {
    Solid,
    Dashed,
    Dotted,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Element {
    #[serde(rename = "type")]
    kind: Kind,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    angle: f64,
    stroke_color: String,
    background_color: String,
    stroke_width: f64,
    stroke_style: StrokeStyle,
    opacity: f64,
    roundness: Option<Value>,
    points: Option<Vec<Point>>,
    start_arrowhead: Option<String>,
    end_arrowhead: Option<String>,
    text: Option<String>,
    font_size: Option<f64>,
    font_family: Option<u32>,
    text_align: Option<TextAlign>,
    line_height: Option<f64>,
    file_id: Option<String>,
    crop: Option<Value>,
    name: Option<String>,
}

struct Shape {
    markup: String,
    corners: Vec<Point>,
    glyph_area: f64,
}

struct Extent {
    low: Point,
    high: Point,
}

impl Extent {
    fn of(points: impl IntoIterator<Item = Point>) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;
        let seed = Self { low: first, high: first };
        Some(points.fold(seed, |held, [x, y]| Self {
            low: [held.low[0].min(x), held.low[1].min(y)],
            high: [held.high[0].max(x), held.high[1].max(y)],
        }))
    }

    fn center(&self) -> Point {
        [(self.low[0] + self.high[0]) / 2.0, (self.low[1] + self.high[1]) / 2.0]
    }
}

struct Sheet<'a> {
    files: &'a HashMap<String, SceneFile>,
    markup: String,
    corners: Vec<Point>,
    undrawn: usize,
    points: usize,
    characters: usize,
    image_bytes: usize,
    image_pixels: u64,
    lines: usize,
    dashes: f64,
    painted: f64,
    traced: f64,
    widest_stroke: f64,
}

fn paint(value: &str) -> Option<&str> {
    if value == TRANSPARENT {
        return Some(NO_PAINT);
    }
    let known = match value.strip_prefix(HEX_MARK) {
        Some(digits) => {
            HEX_LENGTHS.contains(&digits.len())
                && digits.chars().all(|digit| digit.is_ascii_hexdigit())
        }
        None => NAMED_COLORS.contains(&value),
    };
    known.then_some(value)
}

fn escaped(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '\u{fffe}' | '\u{ffff}' => {}
            control if control.is_control() => safe.push(' '),
            plain => safe.push(plain),
        }
    }
    safe
}

fn rotated([x, y]: Point, angle: f64, [cx, cy]: Point) -> Point {
    let (sine, cosine) = angle.sin_cos();
    let (dx, dy) = (x - cx, y - cy);
    [cx + dx * cosine - dy * sine, cy + dx * sine + dy * cosine]
}

fn traced(points: &[Point], curved: bool) -> String {
    let mut path = String::new();
    for (index, [x, y]) in points.iter().enumerate() {
        if index == 0 {
            path.push_str(&format!("M{x:.2} {y:.2}"));
        } else if curved {
            let before = points[index.saturating_sub(2)];
            let start = points[index - 1];
            let after = points[(index + 1).min(points.len() - 1)];
            let first = [0, 1]
                .map(|axis| start[axis] + (points[index][axis] - before[axis]) / CUBIC_TENSION);
            let second = [0, 1]
                .map(|axis| points[index][axis] - (after[axis] - start[axis]) / CUBIC_TENSION);
            path.push_str(&format!(
                "C{:.2} {:.2} {:.2} {:.2} {x:.2} {y:.2}",
                first[0], first[1], second[0], second[1]
            ));
        } else {
            path.push_str(&format!("L{x:.2} {y:.2}"));
        }
    }
    path
}

fn arrowhead(tip: Point, tail: Point) -> String {
    let (dx, dy) = (tail[0] - tip[0], tail[1] - tip[1]);
    let length = (dx.hypot(dy) / 2.0).min(theme::EXCALIDRAW_ARROWHEAD_PX);
    let heading = dy.atan2(dx);
    let wing = |turn: f64| {
        let angle = heading + turn;
        [tip[0] + length * angle.cos(), tip[1] + length * angle.sin()]
    };
    let spread = theme::EXCALIDRAW_ARROWHEAD_RADIANS;
    let head = traced(&[wing(-spread), tip, wing(spread)], false);
    format!(r#"<path fill="none" stroke-dasharray="none" d="{head}"/>"#)
}

fn glyph_area(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * size * size
}

fn dash_array(dash: f64, gap: f64) -> String {
    format!(r#" stroke-dasharray="{dash:.2} {gap:.2}""#)
}

fn data_url_payload(url: &str) -> Option<&str> {
    Some(url.strip_prefix(DATA_SCHEME)?.split_once(BASE64_MARK)?.1)
}

fn raster(payload: &str) -> Option<(ImageFormat, u64)> {
    raster_pixels(&STANDARD.decode(payload).ok()?).filter(|(format, _)| {
        matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    })
}

pub(super) fn raster_pixels(bytes: &[u8]) -> Option<(ImageFormat, u64)> {
    let format = image::guess_format(bytes).ok()?;
    let (width, height) =
        ImageReader::with_format(Cursor::new(bytes), format).into_dimensions().ok()?;
    Some((format, u64::from(width) * u64::from(height)))
}

impl Element {
    fn bounded(&self) -> bool {
        let limit = theme::EXCALIDRAW_MAX_COORDINATE;
        let within = |value: f64| value.abs() <= limit;
        [self.x, self.y, self.width, self.height, self.angle].into_iter().all(within)
            && self.points.iter().flatten().flatten().copied().all(within)
            && (0.0..=theme::EXCALIDRAW_MAX_STROKE_PX).contains(&self.stroke_width)
            && (0.0..=FULL_OPACITY).contains(&self.opacity)
            && self.font_size.is_none_or(|size| size > 0.0 && size <= theme::EXCALIDRAW_MAX_FONT_PX)
            && self
                .line_height
                .is_none_or(|ratio| ratio > 0.0 && ratio <= theme::EXCALIDRAW_MAX_LINE_HEIGHT)
    }

    fn framed(&self, markup: String) -> Shape {
        let [left, top] = self.origin();
        let (right, bottom) = (left + self.width.abs(), top + self.height.abs());
        let corners = vec![[left, top], [right, top], [right, bottom], [left, bottom]];
        Shape { markup, corners, glyph_area: 0.0 }
    }

    fn origin(&self) -> Point {
        [self.x + self.width.min(0.0), self.y + self.height.min(0.0)]
    }

    fn rectangle(&self) -> Shape {
        let [x, y] = self.origin();
        let (width, height) = (self.width.abs(), self.height.abs());
        let radius = match self.roundness {
            Some(_) => (width.min(height) * theme::EXCALIDRAW_CORNER_SHARE)
                .min(theme::EXCALIDRAW_CORNER_MAX_PX),
            None => 0.0,
        };
        self.framed(format!(
            r#"<rect x="{x:.2}" y="{y:.2}" width="{width:.2}" height="{height:.2}" rx="{radius:.2}"/>"#
        ))
    }

    fn ellipse(&self) -> Shape {
        let (rx, ry) = (self.width.abs() / 2.0, self.height.abs() / 2.0);
        let (cx, cy) = (self.x + self.width / 2.0, self.y + self.height / 2.0);
        self.framed(format!(r#"<ellipse cx="{cx:.2}" cy="{cy:.2}" rx="{rx:.2}" ry="{ry:.2}"/>"#))
    }

    fn diamond(&self) -> Shape {
        let (cx, cy) = (self.x + self.width / 2.0, self.y + self.height / 2.0);
        let (right, bottom) = (self.x + self.width, self.y + self.height);
        let outline = traced(&[[cx, self.y], [right, cy], [cx, bottom], [self.x, cy]], false);
        self.framed(format!(r#"<path d="{outline}Z"/>"#))
    }

    fn frame(&self) -> Shape {
        let mut shape = self.rectangle();
        if let Some(name) = &self.name {
            let [x, y] = self.origin();
            let size = theme::EXCALIDRAW_FRAME_NAME_PX;
            let baseline = y - size / 2.0;
            shape.corners.push([x, baseline - size]);
            shape.glyph_area = glyph_area(name, size);
            shape.markup.push_str(&format!(
                r#"<text x="{x:.2}" y="{baseline:.2}" font-size="{size}" font-family="sans-serif" stroke="none" fill="{}">{}</text>"#,
                theme::EXCALIDRAW_FRAME_INK,
                escaped(name)
            ));
        }
        shape
    }

    fn line(&self) -> Option<Shape> {
        let points: Vec<Point> =
            self.points.as_ref()?.iter().map(|[x, y]| [self.x + x, self.y + y]).collect();
        let (&first, &last) = (points.first()?, points.last()?);
        if points.len() < 2 {
            return None;
        }
        let path = traced(&points, self.roundness.is_some() && points.len() > 2);
        let gap = (first[0] - last[0]).hypot(first[1] - last[1]);
        let closed = self.kind != Kind::Arrow && gap <= theme::EXCALIDRAW_CLOSED_GAP_PX;
        let fill = if closed { "" } else { r#" fill="none""# };
        let mut markup = format!(r#"<path{fill} d="{path}"/>"#);
        if self.end_arrowhead.is_some() {
            markup.push_str(&arrowhead(last, points[points.len() - 2]));
        }
        if self.start_arrowhead.is_some() {
            markup.push_str(&arrowhead(first, points[1]));
        }
        Some(Shape { markup, corners: points, glyph_area: 0.0 })
    }

    fn words(&self, ink: &str) -> Option<Shape> {
        let (text, size) = (self.text.as_ref()?, self.font_size?);
        let lines: Vec<&str> = text.split('\n').collect();
        let height = match self.line_height {
            Some(ratio) => ratio * size,
            None => self.height.abs() / lines.len() as f64,
        };
        let (anchor, x) = match self.text_align {
            Some(TextAlign::Center) => ("middle", self.x + self.width / 2.0),
            Some(TextAlign::Right) => ("end", self.x + self.width),
            Some(TextAlign::Left) | None => ("start", self.x),
        };
        let monospace = self.font_family.is_some_and(|font| MONOSPACE_FONTS.contains(&font));
        let family = if monospace { "monospace" } else { "sans-serif" };
        let mut markup = format!(
            r#"<g stroke="none" fill="{ink}" font-size="{size:.2}" font-family="{family}" text-anchor="{anchor}">"#
        );
        for (index, line) in lines.into_iter().enumerate().filter(|(_, line)| !line.is_empty()) {
            let middle = self.y + (index as f64 + 0.5) * height;
            let baseline = middle + size * theme::EXCALIDRAW_BASELINE_SHARE;
            markup.push_str(&format!(
                r#"<text xml:space="preserve" x="{x:.2}" y="{baseline:.2}">{}</text>"#,
                escaped(line)
            ));
        }
        markup.push_str("</g>");
        Some(Shape { glyph_area: glyph_area(text, size), ..self.framed(markup) })
    }
}

impl<'a> Sheet<'a> {
    fn new(files: &'a HashMap<String, SceneFile>) -> Self {
        Self {
            files,
            markup: String::new(),
            corners: Vec::new(),
            undrawn: 0,
            points: 0,
            characters: 0,
            image_bytes: 0,
            image_pixels: 0,
            lines: 0,
            dashes: 0.0,
            painted: 0.0,
            traced: 0.0,
            widest_stroke: 0.0,
        }
    }

    fn picture(&mut self, element: &Element) -> Option<Shape> {
        if element.crop.is_some() {
            return None;
        }
        let payload = data_url_payload(&self.files.get(element.file_id.as_ref()?)?.data_url)?;
        self.image_bytes += payload.len();
        if self.image_bytes > theme::EXCALIDRAW_MAX_IMAGE_BYTES {
            return None;
        }
        let (format, pixels) = raster(payload)?;
        self.image_pixels = self.image_pixels.saturating_add(pixels);
        if self.image_pixels > theme::EXCALIDRAW_MAX_IMAGE_PIXELS {
            return None;
        }
        let [x, y] = element.origin();
        Some(element.framed(format!(
            r#"<image x="{x:.2}" y="{y:.2}" width="{:.2}" height="{:.2}" opacity="{:.2}" preserveAspectRatio="none" href="{DATA_SCHEME}{}{BASE64_MARK}{payload}"/>"#,
            element.width.abs(),
            element.height.abs(),
            element.opacity / FULL_OPACITY,
            format.to_mime_type()
        )))
    }

    fn drawn(&mut self, element: &Element) -> Option<()> {
        if !element.bounded() {
            return None;
        }
        let ink = paint(&element.stroke_color)?;
        let fill = paint(&element.background_color)?;
        let shape = match element.kind {
            Kind::Rectangle => element.rectangle(),
            Kind::Ellipse => element.ellipse(),
            Kind::Diamond => element.diamond(),
            Kind::Frame | Kind::Magicframe => element.frame(),
            Kind::Arrow | Kind::Line | Kind::Freedraw => element.line()?,
            Kind::Text => element.words(ink)?,
            Kind::Image => self.picture(element)?,
        };
        let extent = Extent::of(shape.corners.iter().copied())?;
        let center = extent.center();
        let width = element.stroke_width;
        let length: f64 = shape
            .corners
            .windows(2)
            .map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]))
            .sum();
        self.traced += length;
        self.widest_stroke = self.widest_stroke.max(width);
        self.painted += length * width + shape.glyph_area;
        if fill != NO_PAINT || element.kind == Kind::Image {
            self.painted += (extent.high[0] - extent.low[0]) * (extent.high[1] - extent.low[1]);
        }
        let dashes = length / theme::EXCALIDRAW_DOT_GAP_PX;
        let dash = match element.stroke_style {
            _ if self.dashes + dashes > theme::EXCALIDRAW_MAX_DASHES => String::new(),
            StrokeStyle::Solid => String::new(),
            StrokeStyle::Dashed => {
                dash_array(theme::EXCALIDRAW_DASH_PX, width + theme::EXCALIDRAW_DASH_GAP_PX)
            }
            StrokeStyle::Dotted => {
                dash_array(theme::EXCALIDRAW_DOT_PX, width + theme::EXCALIDRAW_DOT_GAP_PX)
            }
        };
        if !dash.is_empty() {
            self.dashes += dashes;
        }
        let opacity = element.opacity / FULL_OPACITY;
        self.markup.push_str(&format!(
            r#"<g transform="rotate({:.3} {:.2} {:.2})" fill-opacity="{opacity:.2}" stroke-opacity="{opacity:.2}" stroke="{ink}" fill="{fill}" stroke-width="{width:.2}" stroke-linecap="round" stroke-linejoin="round"{dash}>{}</g>"#,
            element.angle.to_degrees(),
            center[0],
            center[1],
            shape.markup
        ));
        let corners = shape.corners.into_iter();
        self.corners.extend(corners.map(|corner| rotated(corner, element.angle, center)));
        Some(())
    }

    fn add(&mut self, element: Value) -> Result<(), DrawingError> {
        let Ok(element) = serde_json::from_value::<Element>(element) else {
            self.undrawn += 1;
            return Ok(());
        };
        self.points += element.points.iter().map(Vec::len).sum::<usize>();
        self.characters += [&element.text, &element.name]
            .into_iter()
            .flatten()
            .map(|text| text.len())
            .sum::<usize>();
        self.lines += element.text.iter().map(|text| text.split('\n').count()).sum::<usize>();
        if self.points > theme::EXCALIDRAW_MAX_POINTS
            || self.lines > theme::EXCALIDRAW_MAX_TEXT_LINES
            || self.characters > theme::EXCALIDRAW_MAX_TEXT_BYTES
        {
            return Err(DrawingError::TooLarge);
        }
        if self.drawn(&element).is_none() {
            self.undrawn += 1;
        }
        Ok(())
    }

    fn finish(self, background: Option<&str>) -> Result<Drawing, DrawingError> {
        let extent = Extent::of(self.corners).ok_or(DrawingError::Empty)?;
        let margin = theme::EXCALIDRAW_MARGIN_PX + self.widest_stroke / 2.0;
        let [left, top] = extent.low.map(|edge| edge - margin);
        let [width, height] =
            [0, 1].map(|axis| extent.high[axis] - extent.low[axis] + margin * 2.0);
        let scale = (theme::EXCALIDRAW_MAX_SIDE_PX / width.max(height)).min(1.0);
        let work = self.painted * scale + self.traced * theme::EXCALIDRAW_EDGE_COST_PX;
        if work > width * height * scale * theme::EXCALIDRAW_MAX_OVERDRAW {
            return Err(DrawingError::TooLarge);
        }
        let [across, down] = [width, height].map(|side| (side * scale).max(1.0).round() as u32);
        let sheet = |color: &str| {
            format!(
                r#"<rect x="{left:.2}" y="{top:.2}" width="{width:.2}" height="{height:.2}" fill="{color}"/>"#
            )
        };
        let tint: String = background.and_then(paint).map(sheet).into_iter().collect();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{across}" height="{down}" viewBox="{left:.2} {top:.2} {width:.2} {height:.2}">{}{tint}{}</svg>"#,
            sheet(PAPER),
            self.markup
        );
        Ok(Drawing {
            svg,
            dimensions: ImageDimensions { width: across, height: down },
            undrawn: self.undrawn,
            view: [left, top, width, height].map(|side| side.round() as i32),
        })
    }
}

pub fn excalidraw_drawing(source: &[u8]) -> Result<Drawing, DrawingError> {
    if source.len() > git_engine::MAX_IMAGE_BLOB_BYTES {
        return Err(DrawingError::TooLarge);
    }
    let Scene { elements, app_state, files } =
        serde_json::from_slice(source).map_err(|_| DrawingError::Malformed)?;
    if elements.len() > theme::EXCALIDRAW_MAX_ELEMENTS {
        return Err(DrawingError::TooLarge);
    }
    let mut sheet = Sheet::new(&files);
    for element in elements {
        if element.get(DELETED_FIELD).and_then(Value::as_bool) != Some(true) {
            sheet.add(element)?;
        }
    }
    sheet.finish(app_state.and_then(|state| state.view_background_color).as_deref())
}

pub fn drawing_preview(source: &[u8]) -> ImagePreview {
    let bytes = source.len() as u64;
    match excalidraw_drawing(source) {
        Ok(Drawing { svg, dimensions, undrawn, view }) => ImagePreview::Ready(ReadyImage {
            image: Arc::new(Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes())),
            bytes,
            dimensions,
            undrawn,
            view: Some(view),
        }),
        Err(DrawingError::TooLarge) => ImagePreview::Notice(ImageNotice::TooLarge { bytes }),
        Err(DrawingError::Malformed | DrawingError::Empty) => {
            ImagePreview::Notice(ImageNotice::Unsupported { bytes })
        }
    }
}
